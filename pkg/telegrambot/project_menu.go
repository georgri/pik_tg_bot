package telegrambot

import (
	"crypto/sha256"
	"encoding/base64"
	"fmt"
	"html"
	"strconv"
	"strings"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/flatstorage"
	"github.com/georgri/pik_tg_bot/pkg/util"
)

type menuButton struct {
	Text string `json:"text"`
	Data string `json:"callback_data"`
}

type inlineKeyboard struct {
	Rows [][]menuButton `json:"inline_keyboard"`
}

type projectMenu struct {
	text     string
	keyboard inlineKeyboard
}

// Callback data is limited to 64 bytes. These stable keys also let buttons in
// old messages survive feed reordering and bot restarts.
func menuKey(value string) string {
	sum := sha256.Sum256([]byte(value))
	return base64.RawURLEncoding.EncodeToString(sum[:12])
}

func menuProject(key string) (BlockInfo, bool) {
	for _, blocks := range []BlockInfoMap{pikBlocks(), a101Published.Load().blocks(), samoletPublished.Load().blocks()} {
		for slug, block := range blocks {
			if menuKey(slug) == key {
				block.Slug = slug
				return block, true
			}
		}
	}
	return BlockInfo{}, false
}

type dumpFilter struct {
	rooms  string
	finish string
}

func (f dumpFilter) button(label, command, key string) menuButton {
	return menuButton{label, strings.Join([]string{command, key, f.rooms, f.finish}, "|")}
}

func (f dumpFilter) matches(flat *flatstorage.Flat) bool {
	return (f.rooms == "" || f.rooms == strconv.Itoa(int(flat.Rooms))) &&
		(f.finish == "" || f.finish == menuKey(flat.FinishName()))
}

func roomLabel(rooms int8) string {
	switch rooms {
	case -1:
		return "Студия"
	case 0:
		return "Комнатность не указана"
	default:
		return fmt.Sprintf("%d-комн.", rooms)
	}
}

func menuText(name string, subscribed bool) string {
	return fmt.Sprintf("<b>%s</b>\n%s", html.EscapeString(name), subscriptionText(subscribed))
}

func subscriptionText(subscribed bool) string {
	if subscribed {
		return "Подписка включена"
	}
	return "Подписка выключена"
}

func newProjectMenu(chatID int64, slug, command string, filters dumpFilter, flats []flatstorage.Flat, now time.Time) *projectMenu {
	name := slug
	if p := feedProjectBySlug(slug); p != nil {
		name = p.Name
	} else if block, ok := lookupPikBlock(slug); ok {
		name = block.Name
	}
	slug = util.EmbedSlug(slug)
	key := menuKey(slug)
	menu := &projectMenu{text: menuText(name, CheckSubscribed(chatID, slug))}
	menu.keyboard.Rows = [][]menuButton{
		{{"/list", "list"}, filters.button("/dump", DumpCommand, key), filters.button("/dumpavg", DumpAvgCommand, key)},
		{{"/sub", "sub|" + key}, {"/unsub", "unsub|" + key}},
	}

	rooms := map[int8]bool{}
	finishes := map[string]bool{}
	for i := range flats {
		if listedAt(slug, &flats[i], now) {
			rooms[flats[i].Rooms] = true
			finishes[flats[i].FinishName()] = true
		}
	}

	var buttons []menuButton
	for _, label := range util.SortedKeys(finishes) {
		next := filters
		next.finish = menuKey(label)
		if next.finish == filters.finish {
			next.finish = ""
			label = "✓ " + label
		}
		buttons = append(buttons, next.button(label, command, key))
	}
	menu.keyboard.addRows(buttons, 2)
	buttons = nil
	for _, room := range util.SortedKeys(rooms) {
		label := roomLabel(room)
		next := filters
		next.rooms = strconv.Itoa(int(room))
		if next.rooms == filters.rooms {
			next.rooms = ""
			label = "✓ " + label
		}
		buttons = append(buttons, next.button(label, command, key))
	}
	menu.keyboard.addRows(buttons, 4)
	return menu
}

func (keyboard *inlineKeyboard) addRows(buttons []menuButton, width int) {
	for len(buttons) > 0 {
		n := min(len(buttons), width)
		keyboard.Rows = append(keyboard.Rows, buttons[:n])
		buttons = buttons[n:]
	}
}
