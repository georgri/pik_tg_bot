package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/downloader"
)

type a101PriceChange struct {
	downloader.A101Offer
	PreviousPrice int64 `json:"previous_price_rub"`
}

type a101Report struct {
	GeneratedAt  time.Time              `json:"generated_at"`
	OfferCount   int                    `json:"offer_count"`
	ProjectCount int                    `json:"project_count"`
	Baseline     bool                   `json:"baseline"`
	New          []downloader.A101Offer `json:"new_offers"`
	PriceChanges []a101PriceChange      `json:"price_changes"`
}

func runA101(ctx context.Context, path string, out io.Writer, fetch func(context.Context) (downloader.A101Snapshot, error)) error {
	var previous downloader.A101Snapshot
	data, err := os.ReadFile(path)
	baseline := errors.Is(err, os.ErrNotExist)
	switch {
	case baseline:
	case err != nil:
		return fmt.Errorf("read A101 snapshot: %w", err)
	default:
		if err := json.Unmarshal(data, &previous); err != nil {
			return fmt.Errorf("read A101 snapshot: %w", err)
		}
		if previous.GeneratedAt.IsZero() || len(previous.Offers) == 0 {
			return fmt.Errorf("invalid existing A101 snapshot")
		}
	}
	current, err := fetch(ctx)
	if err != nil {
		return err
	}
	if current.GeneratedAt.Before(previous.GeneratedAt) {
		return fmt.Errorf("A101 feed is older than saved snapshot: %s < %s", current.GeneratedAt, previous.GeneratedAt)
	}
	report := a101Report{
		GeneratedAt: current.GeneratedAt, OfferCount: len(current.Offers), Baseline: baseline,
		New: []downloader.A101Offer{}, PriceChanges: []a101PriceChange{},
	}
	projects := make(map[string]struct{})
	for id, offer := range current.Offers {
		projects[offer.Project] = struct{}{}
		if baseline {
			continue
		}
		old, exists := previous.Offers[id]
		switch {
		case !exists:
			report.New = append(report.New, offer)
		case old.Price != offer.Price:
			report.PriceChanges = append(report.PriceChanges, a101PriceChange{offer, old.Price})
		}
	}
	report.ProjectCount = len(projects)
	sort.Slice(report.New, func(i, j int) bool { return report.New[i].ID < report.New[j].ID })
	sort.Slice(report.PriceChanges, func(i, j int) bool { return report.PriceChanges[i].ID < report.PriceChanges[j].ID })
	if err := saveA101(path, current); err != nil {
		return fmt.Errorf("save A101 snapshot: %w", err)
	}
	return json.NewEncoder(out).Encode(report)
}

func saveA101(path string, snapshot downloader.A101Snapshot) error {
	dir := filepath.Dir(path)
	if err := os.MkdirAll(dir, 0755); err != nil {
		return err
	}
	tmp, err := os.CreateTemp(dir, ".a101-*")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	if err := json.NewEncoder(tmp).Encode(snapshot); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	return os.Rename(tmp.Name(), path)
}
