package telegrambot

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"os"
	"strconv"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/downloader"
	"github.com/georgri/pik_tg_bot/pkg/flatstorage"
	"github.com/georgri/pik_tg_bot/pkg/util"
)

const a101Prefix = "a101_"

func readA101Catalog(path string) (*feedCatalog, error) {
	catalog, err := readFeedCatalog(path, a101Prefix)
	if err != nil {
		return nil, err
	}
	for _, p := range catalog.Projects {
		p.Name = util.SingleLine(p.Name)
		for i := range p.Flats {
			flat := &p.Flats[i]
			flat.BlockName = flatstorage.NullString(util.SingleLine(string(flat.BlockName)))
			flat.BulkName = flatstorage.NullString(util.SingleLine(string(flat.BulkName)))
			label := util.SingleLine(flat.FinishLabel)
			finish := a101FinishType(label)
			if flat.FinishLabel != label || flat.FinishType != finish {
				flat.FinishLabel, flat.FinishType = label, finish
				// Recalculate the averages from currently advertised offers on the first poll.
				catalog.ImportedAt = time.Time{}
			}
		}
	}
	return catalog, nil
}

func a101FinishType(label string) int8 {
	switch label {
	case "чистовая отделка", "под ключ":
		return 1
	case "предчистовая отделка", "white box":
		return 2
	case "черновая отделка":
		return 3
	default:
		return 0
	}
}

func a101Flat(o downloader.A101Offer) (flatstorage.Flat, error) {
	id, err := strconv.ParseInt(o.ID, 10, 64)
	if err != nil || id <= 0 || o.ProjectID <= 0 || o.Area < 1 {
		return flatstorage.Flat{}, fmt.Errorf("invalid A101 flat %q in %q (project ID %d, area %g)", o.ID, o.Project, o.ProjectID, o.Area)
	}
	slug := a101Prefix + strconv.FormatInt(o.ProjectID, 10)
	date := "unknown"
	if o.Ready {
		date = ""
	} else if month := map[string]int{"first": 3, "second": 6, "third": 9, "fourth": 12}[o.ReadyQuarter]; month != 0 && o.ReadyYear > 0 {
		date = fmt.Sprintf("%04d-%02d-01", o.ReadyYear, month)
	}
	label := o.Renovation
	if label == "" {
		label = "отделка не указана"
	}
	return flatstorage.Flat{ID: id, ListingURL: o.URL, Area: o.Area, Price: o.Price, Rooms: o.Rooms, Floor: o.Floor,
		BlockName: flatstorage.NullString(o.Project), BlockSlug: flatstorage.NullString(slug), BulkName: flatstorage.NullString(o.Section),
		FinishType: a101FinishType(label), FinishLabel: label, SettlementDate: flatstorage.NullString(date), Status: "free"}, nil
}

// Use prices already observed by the previous one-shot production release as
// the first history point for matching apartments on the initial import.
func a101Baseline() (*downloader.A101Snapshot, error) {
	if util.GetEnvType() != util.EnvTypeProd {
		return nil, nil
	}
	data, err := os.ReadFile("data/a101.json")
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var snapshot downloader.A101Snapshot
	if err = json.Unmarshal(data, &snapshot); err != nil {
		return nil, err
	}
	if snapshot.GeneratedAt.IsZero() || len(snapshot.Offers) == 0 {
		return nil, fmt.Errorf("invalid data/a101.json")
	}
	return &snapshot, nil
}

func mergeA101(prev *feedCatalog, feed downloader.A101Snapshot, baseline *downloader.A101Snapshot) (*feedCatalog, map[string][]string, []BlockInfo, error) {
	if len(feed.Offers) == 0 || feed.GeneratedAt.Before(prev.GeneratedAt) || (baseline != nil && feed.GeneratedAt.Before(baseline.GeneratedAt)) {
		return nil, nil, nil, fmt.Errorf("empty or outdated A101 feed: %s", feed.GeneratedAt)
	}
	groups := map[string]*feedProject{}
	for _, o := range feed.Offers {
		f, err := a101Flat(o)
		if err != nil {
			return nil, nil, nil, err
		}
		slug := string(f.BlockSlug)
		if groups[slug] == nil {
			groups[slug] = &feedProject{Name: o.Project}
		}
		groups[slug].Flats = append(groups[slug].Flats, f)
	}
	next, messages, projects := mergeFeedProjects(prev, groups, feed.GeneratedAt, time.Now(), baseline)
	return next, messages, projects, nil
}

func updateA101(ctx context.Context, path string) error {
	prev := a101Published.Load()
	if prev == nil {
		var err error
		prev, err = readA101Catalog(path)
		if err != nil {
			return err
		}
		a101Published.Store(prev)
	}
	// Most polls only read the generation date at the start of the 35 MB
	// document. Periodically revalidate the whole feed to refresh last-seen times.
	previousDate := prev.GeneratedAt
	if time.Since(prev.ImportedAt) >= flatstorage.FileMaxUpdatePeriod {
		previousDate = time.Time{}
	}
	feed, err := downloader.FetchA101Since(ctx, previousDate)
	if err != nil {
		return err
	}
	if feed.Offers == nil {
		return nil
	}
	var baseline *downloader.A101Snapshot
	if prev.GeneratedAt.IsZero() {
		baseline, err = a101Baseline()
		if err != nil {
			return err
		}
	}
	next, messages, newProjects, err := mergeA101(prev, feed, baseline)
	if err != nil {
		return err
	}
	return publishFeed(path, &a101Published, next, messages, newProjects, "#NewA101Projects")
}

func runA101Updates(ctx context.Context) {
	path := fmt.Sprintf("data/a101_catalog_%s.json", util.GetEnvType().String())
	for ctx.Err() == nil {
		if err := updateA101(ctx, path); err != nil && ctx.Err() == nil {
			log.Printf("A101 update failed: %v", err)
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(invokeEvery):
		}
	}
}
