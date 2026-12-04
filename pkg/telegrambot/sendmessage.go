package telegrambot

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"github.com/georgri/pik_tg_bot/pkg/util"
	"io"
	"log"
	"mime/multipart"
	"net/http"
	"net/url"
	"strings"
	"time"
)

const (
	TestChatID = -1002057808675

	messageCharLimit = 4000
)

// An example of how to send message with test bot:
// i.e. https://api.telegram.org/bot{token}/sendMessage?chat_id={chat_id}&text={text}

type telegramMessage struct {
	chatID     int64
	text       string
	img        []byte
	imgCaption string
	mustPin    bool
}

var messageChannel chan telegramMessage

func init() {
	messageChannel = make(chan telegramMessage, 1024)
	go func(messages <-chan telegramMessage) {
		// TODO: graceful degradation?
		for msg := range messages {
			err := SendMessageWithPin(msg.chatID, msg.text, msg.img, msg.imgCaption, msg.mustPin)
			if err != nil {
				log.Printf("failed to send message to chatID %v: %v", msg.chatID, err)
			}
		}
	}(messageChannel)
}

func SendTestMessage(text string) error {
	return SendMessage(TestChatID, text)
}

func SendMessage(chatID int64, text string) error {
	SendMessageWithPinAsync(chatID, text, false)
	// todo: handle errors?
	return nil
}

func SendMessageWithPinAsync(chatID int64, text string, mustPin bool) {
	SendMessageWithImgAsync(chatID, text, nil, "", mustPin)
}

func SendMessageWithImgAsync(chatID int64, text string, img []byte, imgCaption string, mustPin bool) {
	messageChannel <- telegramMessage{
		chatID:     chatID,
		text:       text,
		mustPin:    mustPin,
		img:        img,
		imgCaption: imgCaption,
	}
}

func SendMessageWithPin(chatID int64, text string, img []byte, imgCaption string, mustPin bool) error {
	token := util.GetBotToken()

	chunks := SplitTextIntoSendableChunks(text)

	var messageIDToDefer int64
	for i, msg := range chunks {
		messageID, err := sendMessageWithToken(token, chatID, msg)
		if err != nil {
			return err
		}
		if len(chunks) > 1 && i == 0 && mustPin {
			messageIDToDefer = messageID
		}
	}

	if len(img) > 0 {
		err := sendImageWithToken(token, chatID, imgCaption, img)
		if err != nil {
			return err
		}
	}

	if mustPin && messageIDToDefer != 0 {
		err := PinMessage(token, chatID, messageIDToDefer)
		if err != nil {
			return err
		}
	}

	return nil
}

type PinResponse struct {
	OK          bool   `json:"ok"`
	Result      bool   `json:"result"`
	ErrorCode   int64  `json:"error_code"`
	Description string `json:"description"`
}

func PinMessage(token string, chatID int64, messageID int64) error {
	pinMessageUrl := fmt.Sprintf("https://api.telegram.org/bot%v/pinChatMessage", token)

	values := url.Values{
		"chat_id":    []string{fmt.Sprintf("%v", chatID)},
		"message_id": []string{fmt.Sprintf("%v", messageID)},
		//"disable_notification": []string{"False"},
	}

	// post http request
	resp, err := http.PostForm(pinMessageUrl, values)
	if err != nil {
		return err
	}

	if resp.ContentLength < 0 {
		return fmt.Errorf("can't read body because content len < 0: %v", resp.Request.URL)
	}

	// example of response:
	// {"ok":true"}}
	body := make([]byte, resp.ContentLength)
	_, err = resp.Body.Read(body)
	if err != nil {
		return fmt.Errorf("error while reading Body: %v", resp.Request.URL)
	}

	pinResponse := &PinResponse{}
	err = json.Unmarshal(body, pinResponse)
	if err != nil {
		return fmt.Errorf("error while unmarshalling Body: %v", string(body))
	}

	if !pinResponse.OK || !pinResponse.Result {
		return fmt.Errorf("pin response is not OK: %v", string(body))
	}

	return nil
}

type SendResponse struct {
	Description string `json:"description"`
	Parameters  struct {
		RetryAfter int `json:"retry_after"`
	} `json:"parameters"`
	OK     bool `json:"ok"`
	Result struct {
		MessageId int64 `json:"message_id"`
	} `json:"result"`
}

func sendMessageWithToken(token string, chatID int64, text string) (int64, error) {

	sendMessageUrl := fmt.Sprintf("https://api.telegram.org/bot%v/sendMessage", token)

	values := url.Values{
		"chat_id":                  []string{fmt.Sprintf("%v", chatID)},
		"text":                     []string{text},
		"parse_mode":               []string{"HTML"},
		"disable_web_page_preview": []string{"True"},
	}
	// A large apartment dump spans many messages. Resume at the rejected
	// chunk when Telegram returns an explicit flood-control delay.
	for attempt := 0; ; attempt++ {
		resp, err := http.PostForm(sendMessageUrl, values)
		if err != nil {
			return 0, fmt.Errorf("sendMessage transport failed: %w", errors.Unwrap(err))
		}
		var result SendResponse
		err = json.NewDecoder(io.LimitReader(resp.Body, 1<<20)).Decode(&result)
		resp.Body.Close()
		if err != nil {
			return 0, fmt.Errorf("decode sendMessage response (HTTP %d): %w", resp.StatusCode, err)
		}
		if result.OK {
			return result.Result.MessageId, nil
		}
		if resp.StatusCode != http.StatusTooManyRequests || result.Parameters.RetryAfter <= 0 || attempt >= 3 {
			return 0, fmt.Errorf("sendMessage HTTP %d: %s", resp.StatusCode, result.Description)
		}
		time.Sleep(time.Duration(result.Parameters.RetryAfter) * time.Second)
	}
}

func sendImageWithToken(botToken string, chatID int64, caption string, imageData []byte) error {
	url := fmt.Sprintf("https://api.telegram.org/bot%s/sendPhoto", botToken)

	var body bytes.Buffer
	writer := multipart.NewWriter(&body)

	// Add fields
	_ = writer.WriteField("chat_id", fmt.Sprintf("%v", chatID))
	_ = writer.WriteField("caption", caption)

	// Add the image as a form file
	part, err := writer.CreateFormFile("photo", "price_chart.png")
	if err != nil {
		return err
	}
	_, err = part.Write(imageData)
	if err != nil {
		return err
	}

	err = writer.Close()
	if err != nil {
		return err
	}

	// Create HTTP request
	req, err := http.NewRequest("POST", url, &body)
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", writer.FormDataContentType())

	client := &http.Client{}
	resp, err := client.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()

	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("telegram API error while sending image: %s", resp.Status)
	}

	return nil
}

func SplitTextIntoSendableChunks(text string) []string {
	if len(text) == 0 {
		return nil
	}

	lines := strings.Split(text, "\n")

	res := make([]string, 0, 5)
	var bufFrom, bufSize int
	for i, line := range lines {
		if bufSize+len(line) > messageCharLimit {
			res = append(res, strings.Join(lines[bufFrom:i], "\n"))
			bufFrom = i
			bufSize = 0
		}
		bufSize += len(line) + 1
	}

	res = append(res, strings.Join(lines[bufFrom:], "\n"))

	return res
}
