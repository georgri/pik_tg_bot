package telegrambot

import (
	"context"
	"encoding/json"
	"fmt"
	"github.com/georgri/pik_tg_bot/pkg/util"
	"io"
	"log"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"time"
)

const (
	getUpdatesErrorCooldown      = 10 * time.Second
	getUpdatesPollTimeoutSeconds = 300
	getUpdatesLimitMessages      = 100
)

var LatestKnownUpdateID int64

// how to set up a command suggestions:
// https://core.telegram.org/bots/api#setmycommands

// BotUpdatesStruct Struct to get messages updates for bot, example json:
// {"ok":true,"result":[{"update_id":231999257,
// "channel_post":{"message_id":246,"sender_chat":{"id":-1002057808675,"title":"Pik checker bot tester","username":"pik_checker_bot_tester","type":"channel"},"chat":{"id":-1002057808675,"title":"Pik checker bot tester","username":"pik_checker_bot_tester","type":"channel"},"date":1716055758,"text":"test"}},{"update_id":231999258,
// "message":{"message_id":3,"from":{"id":258990915,"is_bot":false,"first_name":"Georgy","last_name":"Riskov","username":"georgri","language_code":"ru","is_premium":true},"chat":{"id":258990915,"first_name":"Georgy","last_name":"Riskov","username":"georgri","type":"private"},"date":1716055868,"text":"/start","entities":[{"offset":0,"length":6,"type":"bot_command"}]}},{"update_id":231999259,
// "message":{"message_id":4,"from":{"id":258990915,"is_bot":false,"first_name":"Georgy","last_name":"Riskov","username":"georgri","language_code":"ru","is_premium":true},"chat":{"id":258990915,"first_name":"Georgy","last_name":"Riskov","username":"georgri","type":"private"},"date":1716056626,"text":"/hello","entities":[{"offset":0,"length":6,"type":"bot_command"}]}},{"update_id":231999260,
// "message":{"message_id":5,"from":{"id":258990915,"is_bot":false,"first_name":"Georgy","last_name":"Riskov","username":"georgri","language_code":"ru","is_premium":true},"chat":{"id":258990915,"first_name":"Georgy","last_name":"Riskov","username":"georgri","type":"private"},"date":1716056923,"text":"\u043f\u0440\u0438\u0432\u0435\u0442!"}}]}
type UpdateStruct struct {
	UpdateId    int64         `json:"update_id"`
	Callback    *menuCallback `json:"callback_query,omitempty"`
	ChannelPost struct {
		MessageId  int64 `json:"message_id"`
		SenderChat struct {
			Id       int64  `json:"id"`
			Title    string `json:"title"`
			Username string `json:"username"`
			Type     string `json:"type"`
		} `json:"sender_chat"`
		Chat struct {
			Id       int64  `json:"id"`
			Title    string `json:"title"`
			Username string `json:"username"`
			Type     string `json:"type"`
		} `json:"chat"`
		Date int    `json:"date"`
		Text string `json:"text"`
	} `json:"channel_post,omitempty"`
	Message struct {
		MessageId int64 `json:"message_id"`
		From      struct {
			Id           int64  `json:"id"`
			IsBot        bool   `json:"is_bot"`
			FirstName    string `json:"first_name"`
			LastName     string `json:"last_name"`
			Username     string `json:"username"`
			LanguageCode string `json:"language_code"`
			IsPremium    bool   `json:"is_premium"`
		} `json:"from"`
		Chat struct {
			Id        int64  `json:"id"`
			FirstName string `json:"first_name"`
			LastName  string `json:"last_name"`
			Username  string `json:"username"`
			Type      string `json:"type"`
		} `json:"chat"`
		Date     int    `json:"date"`
		Text     string `json:"text"`
		Entities []struct {
			Offset int64  `json:"offset"`
			Length int64  `json:"length"`
			Type   string `json:"type"`
		} `json:"entities,omitempty"`
	} `json:"message,omitempty"`
}

type BotUpdatesStruct struct {
	Ok     bool            `json:"ok"`
	Result []*UpdateStruct `json:"result"`
}

func GetUpdatesForever(ctx context.Context, wg *sync.WaitGroup) {
	log.Printf("polling getUpdates forever...")
	for {
		res, err := GetUpdatesOnce()
		if err != nil {
			log.Printf("error while getting updates: %v", err)
			time.Sleep(getUpdatesErrorCooldown)
			continue
		}

		select {
		case <-ctx.Done():
			return
		default:
		}

		ProcessUpdates(res, wg)
	}
}

func GetUpdatesOnce() (*BotUpdatesStruct, error) {

	token := util.GetBotToken()

	getUpdatesUrl := fmt.Sprintf("https://api.telegram.org/bot%v/getUpdates", token)
	safeURL := telegramSafeMethodURL(token, "getUpdates")
	tokenInfo := telegramTokenInfo(token)

	// also need params (see https://core.telegram.org/bots/api#getting-updates):
	// offset = latest known update_id + 1
	// limit = 100
	// allowed_updates = ["message","callback_query"]
	// timeout = 300 (seconds)
	values := url.Values{
		"offset":          []string{fmt.Sprintf("%v", LatestKnownUpdateID+1)},
		"limit":           []string{fmt.Sprintf("%v", getUpdatesLimitMessages)},
		"allowed_updates": []string{`["message","callback_query"]`},
		"timeout":         []string{fmt.Sprintf("%v", getUpdatesPollTimeoutSeconds)},
	}

	// Post request. Use explicit timeout slightly above long-poll timeout.
	client := &http.Client{Timeout: time.Duration(getUpdatesPollTimeoutSeconds+15) * time.Second}
	resp, err := client.PostForm(getUpdatesUrl, values)
	if err != nil {
		return nil, fmt.Errorf("telegram getUpdates request failed: url=%s; token=%s; err=%w", safeURL, tokenInfo, err)
	}
	defer resp.Body.Close()

	// Read body fully; ContentLength may be -1 and Read() can return partial data.
	body, err := io.ReadAll(io.LimitReader(resp.Body, 1<<20)) // 1MiB cap to avoid log bombs
	if err != nil {
		return nil, fmt.Errorf("telegram getUpdates failed to read response body: url=%s; http=%s; token=%s; err=%w", safeURL, resp.Status, tokenInfo, err)
	}

	// If HTTP status is not OK, surface Telegram error "reason" immediately.
	if resp.StatusCode < 200 || resp.StatusCode > 299 {
		var tgErr struct {
			Ok          bool   `json:"ok"`
			ErrorCode   int    `json:"error_code"`
			Description string `json:"description"`
		}
		_ = json.Unmarshal(body, &tgErr)

		apiErr := &TelegramAPIError{
			Method:              "getUpdates",
			Reason:              telegramReason(resp.StatusCode, tgErr.ErrorCode, tgErr.Description),
			URL:                 safeURL,
			StatusCode:          resp.StatusCode,
			Status:              resp.Status,
			ContentType:         resp.Header.Get("Content-Type"),
			TelegramErrorCode:   tgErr.ErrorCode,
			TelegramDescription: tgErr.Description,
			BodySnippet:         telegramBodySnippet(body, 400),
			TokenInfo:           tokenInfo,
		}
		if resp.StatusCode == http.StatusUnauthorized || tgErr.ErrorCode == http.StatusUnauthorized {
			apiErr.Hint = telegramUnauthorizedHint(token)
		}
		return nil, apiErr
	}

	updates := &BotUpdatesStruct{}
	err = json.Unmarshal(body, updates)
	if err != nil {
		return nil, fmt.Errorf("telegram getUpdates failed to parse JSON: url=%s; http=%s; token=%s; body=%q; err=%w",
			safeURL, resp.Status, tokenInfo, telegramBodySnippet(body, 400), err)
	}

	if !updates.Ok {
		// Telegram error responses look like:
		// {"ok":false,"error_code":401,"description":"Unauthorized"}
		var tgErr struct {
			Ok          bool   `json:"ok"`
			ErrorCode   int    `json:"error_code"`
			Description string `json:"description"`
		}
		_ = json.Unmarshal(body, &tgErr)

		errCode := tgErr.ErrorCode
		desc := tgErr.Description
		// If unmarshal didn't populate fields, still keep the raw body snippet for diagnosis.

		apiErr := &TelegramAPIError{
			Method:              "getUpdates",
			Reason:              telegramReason(resp.StatusCode, errCode, desc),
			URL:                 safeURL,
			StatusCode:          resp.StatusCode,
			Status:              resp.Status,
			ContentType:         resp.Header.Get("Content-Type"),
			TelegramErrorCode:   errCode,
			TelegramDescription: desc,
			BodySnippet:         telegramBodySnippet(body, 400),
			TokenInfo:           tokenInfo,
			Hint:                "",
		}
		if resp.StatusCode == http.StatusUnauthorized || errCode == http.StatusUnauthorized {
			apiErr.Hint = telegramUnauthorizedHint(token)
		}
		return nil, apiErr
	}

	return updates, nil
}

func ProcessUpdates(updates *BotUpdatesStruct, wg *sync.WaitGroup) {
	if updates == nil {
		return
	}

	wg.Add(1)
	defer wg.Done()

	for _, update := range updates.Result {
		processUpdate(update)
		LatestKnownUpdateID = util.Max(LatestKnownUpdateID, update.UpdateId)
	}
}

func processUpdate(update *UpdateStruct) {
	if update == nil {
		return
	}
	if update.Callback != nil {
		handleMenuCallback(update.Callback)
		return
	}
	for _, entity := range update.Message.Entities {
		if entity.Type != "bot_command" {
			continue
		}
		offset, length := entity.Offset, entity.Length
		command := strings.TrimLeft(update.Message.Text[offset:offset+length], "/")

		if command == "start" {
			further := strings.TrimLeft(update.Message.Text[offset+length:], " ")
			if len(further) > 0 {
				command = further
			}
		}

		args := update.Message.Text[offset+length:]
		if strings.Contains(command, "_") {
			command, args, _ = strings.Cut(command, "_")
		}
		//args = util.UnEmbedSlug(args)
		switch command {
		case "hello":
			sendHello(update.Message.Chat.Id, update.Message.From.Username)
		case "list":
			sendList(update.Message.Chat.Id, "list")
		case "start":
			sendList(update.Message.Chat.Id, "start")
		case DumpCommand, DumpAvgCommand, DumpInfoCommand:
			sendDump(update.Message.Chat.Id, args, command, dumpFilter{})
		case InfoCommand:
			sendInfo(update.Message.Chat.Id, args, InfoCommand)
		case SubscribeCommand:
			subscribeChat(update.Message.Chat.Id, args)
		case UnsubscribeCommand:
			unsubscribeChat(update.Message.Chat.Id, args)
		}

	}
}
