package telegrambot

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/util"
)

type menuCallback struct {
	ID      string `json:"id"`
	Data    string `json:"data"`
	Message struct {
		ID   int64 `json:"message_id"`
		Chat struct {
			ID int64 `json:"id"`
		} `json:"chat"`
		Text   string          `json:"text"`
		Markup *inlineKeyboard `json:"reply_markup"`
	} `json:"message"`
}

func handleMenuCallback(query *menuCallback) {
	token := util.GetBotToken()
	if err := postMenuAction(token, "answerCallbackQuery", url.Values{"callback_query_id": {query.ID}}); err != nil {
		log.Printf("answerCallbackQuery: %v", err)
	}
	chatID := query.Message.Chat.ID
	if chatID == 0 {
		return
	}
	if query.Data == "list" {
		sendList(chatID, "list")
		return
	}
	args := strings.Split(query.Data, "|")
	if len(args) != 2 && len(args) != 4 {
		return
	}
	block, ok := menuProject(args[1])
	if !ok {
		sendList(chatID, "list")
		return
	}
	switch args[0] {
	case DumpCommand, DumpAvgCommand, DumpInfoCommand:
		var filters dumpFilter
		if len(args) == 4 {
			filters = dumpFilter{rooms: args[2], finish: args[3]}
		} else {
			filters = query.Message.Markup.legacySortFilters(args[1])
		}
		sendDump(chatID, block.Slug, args[0], filters)
	case SubscribeCommand, UnsubscribeCommand:
		if len(args) != 2 {
			return
		}
		if args[0] == SubscribeCommand {
			subscribeChat(chatID, block.Slug)
		} else {
			unsubscribeChat(chatID, block.Slug)
		}
		// Update the status on the keyboard that was clicked as well.
		subscribed := CheckSubscribed(chatID, block.Slug)
		if query.Message.Markup == nil || strings.HasSuffix(query.Message.Text, "\n"+subscriptionText(subscribed)) {
			return
		}
		markup, err := json.Marshal(query.Message.Markup)
		if err == nil {
			err = postMenuAction(token, "editMessageText", url.Values{
				"chat_id": {strconv.FormatInt(chatID, 10)}, "message_id": {strconv.FormatInt(query.Message.ID, 10)},
				"text": {menuText(block.Name, subscribed)}, "parse_mode": {"HTML"}, "reply_markup": {string(markup)},
			})
		}
		if err != nil {
			log.Printf("update project menu: %v", err)
		}
	}
}

// Older sort buttons stored only the project key. In those keyboards the
// finish buttons carry the current rooms and the room buttons carry the
// current finish. Those groups follow the two command rows, in that order.
func (k *inlineKeyboard) legacySortFilters(key string) dumpFilter {
	if k == nil || len(k.Rows) < 4 {
		return dumpFilter{}
	}
	finishes, rooms := k.Rows[2], k.Rows[len(k.Rows)-1]
	if len(finishes) == 0 || len(rooms) == 0 {
		return dumpFilter{}
	}
	finishButton := strings.Split(finishes[0].Data, "|")
	roomButton := strings.Split(rooms[0].Data, "|")
	if len(finishButton) != 4 || len(roomButton) != 4 || finishButton[1] != key || roomButton[1] != key {
		return dumpFilter{}
	}
	return dumpFilter{rooms: finishButton[2], finish: roomButton[3]}
}

func postMenuAction(token, method string, values url.Values) error {
	client := &http.Client{Timeout: 5 * time.Second}
	resp, err := client.PostForm("https://api.telegram.org/bot"+token+"/"+method, values)
	if err != nil {
		return errors.Unwrap(err)
	}
	defer resp.Body.Close()
	var result struct {
		OK          bool   `json:"ok"`
		Description string `json:"description"`
	}
	if err := json.NewDecoder(io.LimitReader(resp.Body, 1<<20)).Decode(&result); err != nil {
		return err
	}
	if !result.OK {
		return fmt.Errorf("%s HTTP %d: %s", method, resp.StatusCode, result.Description)
	}
	return nil
}
