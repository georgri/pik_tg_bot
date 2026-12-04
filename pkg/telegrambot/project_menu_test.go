package telegrambot

import (
	"encoding/json"
	"io"
	"net/http"
	"net/url"
	"os"
	"path"
	"reflect"
	"strings"
	"testing"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/flatstorage"
	"github.com/georgri/pik_tg_bot/pkg/util"
)

type menuTransport func(*http.Request) (*http.Response, error)

func (fn menuTransport) RoundTrip(req *http.Request) (*http.Response, error) { return fn(req) }

func mockMenuAPI(t *testing.T, inspect func(string, url.Values)) {
	t.Helper()
	old := http.DefaultTransport
	t.Cleanup(func() { http.DefaultTransport = old })
	http.DefaultTransport = menuTransport(func(r *http.Request) (*http.Response, error) {
		method := path.Base(r.URL.Path)
		if method != "sendPhoto" {
			if err := r.ParseForm(); err != nil {
				t.Fatal(err)
			}
		}
		inspect(method, r.PostForm)
		body := `{"ok":true,"result":{"message_id":123}}`
		switch method {
		case "answerCallbackQuery", "pinChatMessage":
			body = `{"ok":true,"result":true}`
		case "getUpdates":
			body = `{"ok":true,"result":[]}`
		}
		return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader(body)), ContentLength: int64(len(body))}, nil
	})
}

func findButton(t *testing.T, menu *projectMenu, label string) menuButton {
	t.Helper()
	if menu == nil {
		t.Fatal("missing menu")
	}
	for _, row := range menu.keyboard.Rows {
		for _, button := range row {
			if len(button.Data) == 0 || len(button.Data) > 64 {
				t.Fatalf("invalid callback size for %q", button.Text)
			}
			if button.Text == label {
				return button
			}
		}
	}
	t.Fatalf("no button %q in %v", label, menu.keyboard)
	return menuButton{}
}

func TestProjectMenuCommandsAndFilters(t *testing.T) {
	wd, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Chdir(t.TempDir()); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.Chdir(wd) })
	if err := os.Mkdir("data", 0755); err != nil {
		t.Fatal(err)
	}
	slug := "a101_123"
	now := time.Now()
	flats := []flatstorage.Flat{
		{ID: 1, Rooms: 1, Price: 1000000, AveragePrice: 100000, FinishLabel: "черновая отделка"},
		{ID: 2, Rooms: 2, Price: 2000000, AveragePrice: 400000, FinishLabel: "черновая отделка"},
		{ID: 3, Rooms: 1, Price: 3000000, AveragePrice: 300000, FinishLabel: "чистовая отделка"},
		{ID: 4, Rooms: 3, Price: 4000000, AveragePrice: 400000, FinishLabel: "под ключ"},
		{ID: 5, Rooms: 2, Price: 1500000, AveragePrice: 100000, FinishLabel: "черновая отделка"},
	}
	for i := range flats {
		f := &flats[i]
		f.Updated = now.Format(time.RFC3339)
		f.Area, f.BlockSlug, f.BlockName = 10, flatstorage.NullString(slug), "А & Б"
	}
	flats[3].Updated = now.Add(-48 * time.Hour).Format(time.RFC3339)
	prev := a101Published.Swap(&a101Catalog{Projects: map[string]*a101Project{slug: {Name: "А & Б", MessageData: flatstorage.MessageData{Flats: flats}}}})
	t.Cleanup(func() { a101Published.Store(prev) })
	var edited string
	mockMenuAPI(t, func(method string, v url.Values) {
		switch method {
		case "answerCallbackQuery":
			if v.Get("callback_query_id") != "click" {
				t.Fatal("missing callback ID")
			}
		case "editMessageText":
			edited = v.Get("text")
			if v.Get("message_id") != "99" || !strings.Contains(v.Get("reply_markup"), "inline_keyboard") {
				t.Fatal("lost original keyboard")
			}
		default:
			t.Fatalf("unexpected Telegram call %q", method)
		}
	})
	run := interceptCommandMessages(t)
	for _, cmd := range []string{"/list", "/dump", "/dumpavg", "/start dump_missing"} {
		if run(cmd).menu != nil {
			t.Fatalf("menu on picker %q", cmd)
		}
	}
	click := func(msg telegramMessage, label string) telegramMessage {
		t.Helper()
		q := &menuCallback{ID: "click", Data: findButton(t, msg.menu, label).Data}
		q.Message.Chat.ID, q.Message.ID = msg.chatID, 99
		q.Message.Text, q.Message.Markup = msg.menu.text, &msg.menu.keyboard
		processUpdate(&UpdateStruct{Callback: q})
		select {
		case next := <-messageChannel:
			if next.chatID != msg.chatID {
				t.Fatal("wrong chat")
			}
			return next
		default:
			t.Fatalf("no response to %q", label)
			return telegramMessage{}
		}
	}
	all := run("/start dumpavg_" + slug)
	if all.menu == nil || !strings.Contains(all.menu.text, "А &amp; Б") || !strings.Contains(all.menu.text, "выключена") {
		t.Fatal("incorrect initial menu")
	}
	for _, name := range []string{"/list", "/dump", "/dumpavg", "/sub", "/unsub", "черновая", "чистовая", "1-комн.", "2-комн."} {
		findButton(t, all.menu, name)
	}
	for _, row := range all.menu.keyboard.Rows {
		for _, b := range row {
			if b.Text == "под ключ" || b.Text == "3-комн." {
				t.Fatal("stale filter")
			}
		}
	}
	rough := click(all, "черновая")
	first, second := strings.Index(rough.text, "info_"+slug+"_1"), strings.Index(rough.text, "info_"+slug+"_2")
	if first < 0 || second < 0 || first < second || strings.Contains(rough.text, "info_"+slug+"_3") {
		t.Fatal("finish filter or dumpavg sorting failed")
	}
	double := click(rough, "2-комн.")
	if strings.Count(double.text, "?start=info_") != 2 || !strings.Contains(double.text, "info_"+slug+"_2") || !strings.Contains(double.text, "info_"+slug+"_5") {
		t.Fatal("combined filters failed")
	}
	if empty := click(double, "чистовая"); !strings.Contains(empty.text, "квартир нет") || empty.menu == nil {
		t.Fatal("cannot recover from empty intersection")
	}
	if cleared := click(double, "✓ 2-комн."); cleared.text != rough.text {
		t.Fatal("clearing rooms also cleared finish")
	}
	checkSwitch := func(source telegramMessage) {
		t.Helper()
		byPrice := click(source, "/dump")
		lines := strings.Split(byPrice.text, "\n")
		if len(lines) != 3 || !strings.Contains(lines[1], "info_"+slug+"_5") || !strings.Contains(lines[2], "info_"+slug+"_2") {
			t.Fatal("switch to price sorting changed the selection or order")
		}
		byAvg := click(byPrice, "/dumpavg")
		if byAvg.text != double.text || byAvg.text == byPrice.text {
			t.Fatal("switch back to avg did not restore the filtered order")
		}
		findButton(t, byAvg.menu, "✓ 2-комн.")
		findButton(t, byAvg.menu, "✓ черновая")
	}
	checkSwitch(double)
	// Replay a filtered keyboard that Telegram delivered before sort buttons
	// included the filter values in their own callback data.
	double.menu.keyboard.Rows[0][1].Data = "dump|" + menuKey(slug)
	double.menu.keyboard.Rows[0][2].Data = "dumpavg|" + menuKey(slug)
	checkSwitch(double)
	if click(all, "/list").menu != nil {
		t.Fatal("menu on list button")
	}
	history := run("/start info_" + slug + "_1")
	findButton(t, history.menu, "2-комн.")
	if absent := run("/start info_" + slug + "_999"); absent.menu != nil {
		t.Fatal("menu after missing history")
	}
	click(history, "/sub")
	if !strings.HasSuffix(edited, "Подписка включена") {
		t.Fatal("subscription edit missing")
	}
	on := run("/dump_" + slug)
	if !strings.HasSuffix(on.menu.text, "Подписка включена") {
		t.Fatal("subscription not reflected")
	}
	click(on, "/unsub")
	if !strings.HasSuffix(edited, "Подписка выключена") {
		t.Fatal("unsubscribe edit missing")
	}
}

func TestPikMenuDelivery(t *testing.T) {
	now := time.Now()
	menu := newProjectMenu(123, "i-les", DumpCommand, dumpFilter{}, []flatstorage.Flat{{Rooms: -1, FinishType: 2, Updated: now.Format(time.RFC3339)}}, now)
	findButton(t, menu, "Студия")
	key := strings.Split(findButton(t, menu, "whitebox").Data, "|")[1]
	b, ok := menuProject(key)
	if !ok || b.Slug != util.EmbedSlug("i-les") {
		t.Fatal("PIK project mismatch")
	}
	var calls []string
	mockMenuAPI(t, func(method string, v url.Values) {
		if method == "getUpdates" && v.Get("allowed_updates") != `["message","callback_query"]` {
			t.Fatal("callbacks absent from polling")
		}
		if raw := v.Get("reply_markup"); raw != "" {
			var k inlineKeyboard
			if err := json.Unmarshal([]byte(raw), &k); err != nil || !reflect.DeepEqual(k, menu.keyboard) || v.Get("text") != menu.text {
				t.Fatal("invalid menu payload")
			}
			method += " with menu"
		}
		calls = append(calls, method)
	})
	if _, err := GetUpdatesOnce(); err != nil {
		t.Fatal(err)
	}
	m := telegramMessage{chatID: 123, text: strings.Repeat("я", 4096) + "\nlast row", img: []byte("chart"), imgCaption: "chart", mustPin: true, menu: menu}
	if err := m.send("test"); err != nil {
		t.Fatal(err)
	}
	want := []string{"getUpdates", "sendMessage", "sendMessage", "sendPhoto", "pinChatMessage", "sendMessage with menu"}
	if !reflect.DeepEqual(calls, want) {
		t.Fatalf("calls %v, want %v", calls, want)
	}
}
