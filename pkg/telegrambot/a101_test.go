package telegrambot

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/downloader"
	"github.com/georgri/pik_tg_bot/pkg/util"
)

// Drive the actual command dispatcher and inspect its outgoing Telegram queue.
func interceptCommands(t *testing.T) func(string) string {
	t.Helper()
	run := interceptCommandMessages(t)
	return func(command string) string { return run(command).text }
}

func interceptCommandMessages(t *testing.T) func(string) telegramMessage {
	t.Helper()
	old := messageChannel
	messageChannel = make(chan telegramMessage, 20)
	t.Cleanup(func() { messageChannel = old })
	return func(command string) telegramMessage {
		t.Helper()
		update := &UpdateStruct{}
		update.Message.Chat.Id = 1234567
		update.Message.Text = command
		size := len(strings.SplitN(command, " ", 2)[0])
		update.Message.Entities = append(update.Message.Entities, struct {
			Offset int64  `json:"offset"`
			Length int64  `json:"length"`
			Type   string `json:"type"`
		}{0, int64(size), "bot_command"})
		processUpdate(update)
		select {
		case msg := <-messageChannel:
			return msg
		default:
			t.Fatalf("no response for %q", command)
			return telegramMessage{}
		}
	}
}

func TestA101CommandsAndHistory(t *testing.T) {
	dir := t.TempDir()
	wd, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	if err = os.Chdir(dir); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.Chdir(wd) })
	if err = os.Mkdir("data", 0755); err != nil {
		t.Fatal(err)
	}
	before := a101Published.Load()
	t.Cleanup(func() { a101Published.Store(before) })
	command := interceptCommands(t)
	date := time.Now().Add(-3 * time.Hour)
	offer := downloader.A101Offer{ID: "10", ProjectID: 111, Project: "Альфа", URL: "https://a101.ru/kvartiry/10", Price: 10000000, Area: 50, Rooms: 2, Floor: 7, Section: "Дом 1", Renovation: "под ключ", ReadyYear: 2028, ReadyQuarter: "third"}
	feed := downloader.A101Snapshot{GeneratedAt: date, Offers: map[string]downloader.A101Offer{"10": offer}}
	seedOffer := offer
	seedOffer.Price = 11000000
	seed := downloader.A101Snapshot{GeneratedAt: date.Add(-time.Hour), Offers: map[string]downloader.A101Offer{"10": seedOffer}}
	first, msgs, blocks, err := mergeA101(&feedCatalog{}, feed, &seed)
	if err != nil || len(msgs) != 0 || len(blocks) != 0 {
		t.Fatalf("first import: %v %v %v", msgs, blocks, err)
	}
	feed.GeneratedAt = date.Add(time.Hour)
	offer.Price = 8500000
	feed.Offers["10"] = offer
	newFlat := offer
	newFlat.ID = "20"
	newFlat.Renovation = "чистовая отделка"
	newFlat.URL = "https://a101.ru/kvartiry/20"
	feed.Offers["20"] = newFlat
	other := offer
	other.ID = "30"
	other.ProjectID = 222
	other.Project = "Бета"
	other.URL = "https://spb.a101.ru/kvartiry/30"
	feed.Offers["30"] = other
	next, msgs, blocks, err := mergeA101(first, feed, nil)
	if err != nil || len(blocks) != 1 || blocks[0].Name != "Бета" {
		t.Fatalf("second import: %v %v", blocks, err)
	}
	updates := strings.Join(msgs["a101_111"], "\n")
	for _, s := range []string{"new flats", "flats dropped prices", "kvartiry/20", "kvartiry/10"} {
		if !strings.Contains(updates, s) {
			t.Fatalf("missing %q in %s", s, updates)
		}
	}
	path := filepath.Join(dir, "catalog.json")
	if err = util.WriteJSONAtomic(path, next); err != nil {
		t.Fatal(err)
	}
	restored, err := readA101Catalog(path)
	if err != nil {
		t.Fatal(err)
	}
	a101Published.Store(restored)
	list := command("/list")
	if strings.Index(list, "ПИК") != 0 || !strings.Contains(list, "\nА101\n") || !strings.Contains(list, "Альфа") || !strings.Contains(list, "sub_a101_111") {
		t.Fatal("missing grouped list or subscription link")
	}
	if s := command("/dump"); !strings.Contains(s, "dump_a101_111") {
		t.Fatal("missing dump picker")
	}
	for _, cmd := range []string{"/dump_a101_111", "/start dumpavg_a101_111", "/dumpinfo a101_111"} {
		s := command(cmd)
		for _, want := range []string{"Альфа", "2r 50.0m2", "f7", "Дом 1", "28Q3", "под ключ", "чист <a ", ">avg+0.0%</a>", "kvartiry/10", "info_a101_111_10"} {
			if !strings.Contains(s, want) {
				t.Fatalf("%s: missing %s in %s", cmd, want, s)
			}
		}
		if strings.Contains(s, "kvartiry/30") {
			t.Fatal("dump leaked another project")
		}
	}
	if s := command("/start info_a101_111_10"); !strings.Contains(s, "11000000") || !strings.Contains(s, "8500000") {
		t.Fatalf("missing history: %s", s)
	}
	if s := command("/sub_a101_111"); !strings.Contains(s, "now subscribed") {
		t.Fatal(s)
	}
	if s := command("/list"); !strings.Contains(s, "unsub_a101_111") {
		t.Fatal("missing unsubscribe link")
	}
	if s := command("/unsub_a101_111"); !strings.Contains(s, "were unsubscribed") {
		t.Fatal(s)
	}
	delete(feed.Offers, "10")
	last, msgs, _, err := mergeA101(restored, feed, nil)
	if err != nil || len(msgs["a101_111"]) != 0 {
		t.Fatalf("unexpected repeat: %v %v", msgs, err)
	}
	var kept bool
	for _, f := range last.Projects["a101_111"].Flats {
		if f.ID == 10 && len(f.PriceHistory) == 3 {
			kept = true
		}
	}
	if !kept {
		t.Fatal("missing listing lost its history")
	}
	feed.GeneratedAt = date
	if _, _, _, err := mergeA101(last, feed, nil); err == nil {
		t.Fatal("accepted older generation")
	}
}

func TestA101DumpFromIndentedCatalog(t *testing.T) {
	before := a101Published.Load()
	t.Cleanup(func() { a101Published.Store(before) })
	command := interceptCommands(t)
	offer := downloader.A101Offer{ID: "52053", ProjectID: 3641076, Project: "Деснаречье", Area: 28, Rooms: 1, Floor: 2, Price: 11436320, URL: "https://a101.ru/kvartiry/52053", ReadyYear: 2027, ReadyQuarter: "third"}
	catalog, _, _, err := mergeA101(&feedCatalog{}, downloader.A101Snapshot{GeneratedAt: time.Now(), Offers: map[string]downloader.A101Offer{offer.ID: offer}}, nil)
	if err != nil {
		t.Fatal(err)
	}
	f := &catalog.Projects["a101_3641076"].Flats[0]
	f.BulkName = "  7.1\n"
	f.FinishLabel = "\r\n       \n  черновая\u00a0  отделка\n  "
	f.FinishType = 0
	path := filepath.Join(t.TempDir(), "catalog.json")
	if err := util.WriteJSONAtomic(path, catalog); err != nil {
		t.Fatal(err)
	}
	saved, err := readA101Catalog(path)
	if err != nil {
		t.Fatal(err)
	}
	if !saved.ImportedAt.IsZero() || saved.Projects["a101_3641076"].Flats[0].FinishType != 3 {
		t.Fatal("old finish classification or averages retained")
	}
	a101Published.Store(saved)
	lines := strings.Split(command("/dump_a101_3641076"), "\n")
	if len(lines) != 2 || lines[0] != "1 flats in Деснаречье" || !strings.HasPrefix(lines[1], "7.1 ") || !strings.Contains(lines[1], " f2 27Q3 черн <a ") || strings.Contains(lines[1], "  ") {
		t.Fatalf("expected one compact listing: %q", lines)
	}
}

func TestA101LiveCommands(t *testing.T) {
	if os.Getenv("A101_LIVE") != "1" {
		t.Skip("set A101_LIVE=1 for the real A101 feed")
	}
	before := a101Published.Swap(nil)
	t.Cleanup(func() { a101Published.Store(before) })
	command := interceptCommands(t)
	path := filepath.Join(t.TempDir(), "catalog.json")
	if err := updateA101(context.Background(), path); err != nil {
		t.Fatal(err)
	}
	cat := a101Published.Load()
	list := command("/list")
	var count int
	for slug, p := range cat.Projects {
		if !strings.Contains(list, "sub_"+slug) {
			t.Fatalf("missing %s in list", slug)
		}
		dump := command("/dump_" + slug)
		if !strings.Contains(dump, p.Name) || strings.Count(dump, "?start=info_") != len(p.Flats) {
			t.Fatalf("incomplete dump for %s", p.Name)
		}
		count += len(p.Flats)
	}
	if err := updateA101(context.Background(), path); err != nil {
		t.Fatal(err)
	}
	t.Logf("live /list and /dump verified for %d flats in %d projects", count, len(cat.Projects))
}
