package telegrambot

import (
	"context"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/downloader"
	"github.com/georgri/pik_tg_bot/pkg/flatstorage"
)

func TestSamoletSnapshotAndCommands(t *testing.T) {
	t.Setenv(samoletConfigEnv, "test")
	old := samoletPublished.Swap(nil)
	t.Cleanup(func() { samoletPublished.Store(old) })
	run := interceptCommandMessages(t)
	wd, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	if err = os.Chdir(t.TempDir()); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.Chdir(wd) })
	if err = os.Mkdir("data", 0700); err != nil {
		t.Fatal(err)
	}
	p := filepath.Join("data", "samolet-test.json")
	if msg := run("/list").text; strings.Contains(msg, "Ожидаем первую загрузку") {
		t.Fatal("unexpected inactive source status")
	}
	a := flatstorage.Flat{ID: 467804, BlockSlug: "samolet_17", BlockName: "Большое Юрлово", ListingURL: "https://samolet.ru/project/bolshoe-yurlovo/flats/467804/", Price: 4769044, Area: 22.2, Rooms: 1, Floor: 11, FinishLabel: "без отделки", Status: "free"}
	b := a
	b.ID++
	b.ListingURL = strings.Replace(b.ListingURL, "467804", "467805", 1)
	stamp := time.Now().UTC().Truncate(time.Second).Add(-3 * time.Hour)
	snap := &downloader.SamoletSnapshot{ObservedAt: stamp, Count: 2, Flats: []flatstorage.Flat{a, b}}
	fetch := func(context.Context) (*downloader.SamoletSnapshot, error) { return snap, nil }
	update := func() {
		t.Helper()
		if err := updateSamolet(context.Background(), p, fetch); err != nil {
			t.Fatal(err)
		}
	}
	update()
	if len(messageChannel) != 0 {
		t.Fatal("first import sent alerts")
	}
	if msg := run("/list").text; !strings.Contains(msg, "\nСамолёт\n") || !strings.Contains(msg, "sub_samolet_17") {
		t.Fatal(msg)
	}
	if s := run("/sub_samolet_17"); !strings.Contains(s.text, "now subscribed") {
		t.Fatal(s.text)
	}
	m := run("/dumpavg_samolet_17")
	if !strings.Contains(m.text, "Последние данные от") || strings.Count(m.text, "?start=info_samolet_17") != 2 {
		t.Fatal(m.text)
	}
	findButton(t, m.menu, "без отделки")
	findButton(t, m.menu, "1-комн.")
	if !strings.Contains(m.menu.text, "Подписка включена") {
		t.Fatal(m.menu.text)
	}
	a.Price = 3970000
	snap = &downloader.SamoletSnapshot{ObservedAt: stamp.Add(20 * time.Minute), Count: 1, Flats: []flatstorage.Flat{a}}
	update()
	if len(messageChannel) == 0 {
		t.Fatal("missing price-drop notification")
	}
	for len(messageChannel) > 0 {
		<-messageChannel
	}
	update()
	if len(messageChannel) != 0 {
		t.Fatal("duplicate notifications")
	}
	if !strings.Contains(run("/unsub_samolet_17").text, "were unsubscribed") {
		t.Fatal("could not unsubscribe")
	}
	saved, err := os.ReadFile(p)
	if err != nil {
		t.Fatal(err)
	}
	samoletPublished.Store(nil)
	denied := func(context.Context) (*downloader.SamoletSnapshot, error) { return nil, downloader.ErrSamoletAccess }
	if err = updateSamolet(context.Background(), p, denied); !errors.Is(err, downloader.ErrSamoletAccess) {
		t.Fatal(err)
	}
	after, err := os.ReadFile(p)
	if err != nil || string(saved) != string(after) {
		t.Fatal("failed download changed disk")
	}
	if s := run("/dump_samolet_17").text; strings.Count(s, "?start=info_samolet_17") != 1 || strings.Contains(s, "467805") || !strings.Contains(s, "467804") {
		t.Fatal(s)
	}
	if s := run("/start info_samolet_17_467804").text; !strings.Contains(s, "4769044") || !strings.Contains(s, "3970000") {
		t.Fatal(s)
	}
	if s := run("/start info_samolet_17_467805").text; !strings.Contains(s, "Price history") {
		t.Fatal("withdrawn apartment lost history")
	}
}

func TestRussianSnapshotHTTPS(t *testing.T) {
	var status = http.StatusNotFound
	body := ""
	calls := 0
	server := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls++
		if r.Method != http.MethodGet || r.URL.Path != "/catalog.json" {
			t.Errorf("unexpected request %s %s", r.Method, r.URL.Path)
		}
		if status == http.StatusFound {
			w.Header().Set("Location", "/elsewhere")
		}
		w.WriteHeader(status)
		io.WriteString(w, body)
	}))
	defer server.Close()
	endpoint := server.URL + "/catalog.json"
	read := func() (*downloader.SamoletSnapshot, error) {
		return readRussianSnapshot(context.Background(), endpoint, server.Client())
	}
	if snap, err := read(); err == nil || snap != nil {
		t.Fatal("missing snapshot was accepted")
	}
	status = http.StatusFound
	if _, err := read(); err == nil || calls != 2 {
		t.Fatal("followed a redirect")
	}
	status, body = http.StatusOK, "<html>"
	if _, err := read(); err == nil {
		t.Fatal("accepted HTML")
	}
	body = `{"observed_at":"2026-03-01T10:00:00Z","count":1,"flats":[{"id":467804}]}`
	snap, err := read()
	if err != nil || snap.Count != 1 || snap.Flats[0].ID != 467804 {
		t.Fatalf("invalid result %v %v", snap, err)
	}
}
