package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/downloader"
)

func TestRunA101Snapshots(t *testing.T) {
	snapshot := func(date time.Time, offers ...downloader.A101Offer) downloader.A101Snapshot {
		s := downloader.A101Snapshot{GeneratedAt: date, Offers: make(map[string]downloader.A101Offer)}
		for _, offer := range offers {
			s.Offers[offer.ID] = offer
		}
		return s
	}
	date := time.Date(2026, 12, 3, 10, 0, 0, 0, time.UTC)
	first := snapshot(date, downloader.A101Offer{ID: "1", Project: "A", Price: 100})
	second := snapshot(date.Add(time.Hour), downloader.A101Offer{ID: "1", Project: "A", Price: 90},
		downloader.A101Offer{ID: "2", Project: "B", Price: 200})

	path := filepath.Join(t.TempDir(), "data", "a101.json")
	var out bytes.Buffer
	run := func(s downloader.A101Snapshot, err error) error {
		out.Reset()
		return runA101(context.Background(), path, &out, func(context.Context) (downloader.A101Snapshot, error) {
			return s, err
		})
	}
	read := func() a101Report {
		t.Helper()
		var result a101Report
		if err := json.Unmarshal(out.Bytes(), &result); err != nil {
			t.Fatal(err)
		}
		return result
	}
	if err := run(first, nil); err != nil {
		t.Fatal(err)
	}
	if got := read(); !got.Baseline || got.OfferCount != 1 || got.ProjectCount != 1 || len(got.New) != 0 {
		t.Fatalf("bad baseline: %+v", got)
	}
	if err := run(second, nil); err != nil {
		t.Fatal(err)
	}
	if got := read(); got.Baseline || got.OfferCount != 2 || got.ProjectCount != 2 || len(got.New) != 1 ||
		got.New[0].ID != "2" || len(got.PriceChanges) != 1 || got.PriceChanges[0].PreviousPrice != 100 ||
		got.PriceChanges[0].Price != 90 {
		t.Fatalf("bad delta: %+v", got)
	}
	if err := run(first, nil); err == nil {
		t.Fatal("older feed should be rejected")
	}
	if err := run(downloader.A101Snapshot{}, errors.New("truncated feed")); err == nil {
		t.Fatal("download error should be reported")
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var saved downloader.A101Snapshot
	if err := json.Unmarshal(data, &saved); err != nil || !saved.GeneratedAt.Equal(second.GeneratedAt) || len(saved.Offers) != 2 {
		t.Fatalf("failed refresh changed snapshot: %+v, %v", saved, err)
	}
	if err := run(second, nil); err != nil {
		t.Fatal(err)
	}
	if got := read(); len(got.New) != 0 || len(got.PriceChanges) != 0 {
		t.Fatalf("replayed changes: %+v", got)
	}
}
