package telegrambot

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"os"
	"strings"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/downloader"
	"github.com/georgri/pik_tg_bot/pkg/util"
)

const samoletConfigEnv = "SAMOLET_SNAPSHOT_URL"

func samoletEnabled() bool { return os.Getenv(samoletConfigEnv) != "" }

func fetchRussianSnapshot(ctx context.Context) (*downloader.SamoletSnapshot, error) {
	return readRussianSnapshot(ctx, os.Getenv(samoletConfigEnv), &http.Client{Timeout: 45 * time.Second})
}

func readRussianSnapshot(ctx context.Context, endpoint string, client *http.Client) (*downloader.SamoletSnapshot, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return nil, err
	}
	if req.URL.Scheme != "https" {
		return nil, errors.New("Samolet snapshot URL must use HTTPS")
	}
	transport := *client
	transport.CheckRedirect = func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }
	res, err := transport.Do(req)
	if err != nil {
		return nil, err
	}
	defer res.Body.Close()
	if res.StatusCode == http.StatusNotFound {
		return nil, errors.New("Russian collector has no complete snapshot yet")
	}
	if res.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("Russian snapshot HTTP %d", res.StatusCode)
	}
	const limit = 64 << 20
	data, err := io.ReadAll(io.LimitReader(res.Body, limit+1))
	if err != nil {
		return nil, err
	}
	if len(data) > limit {
		return nil, errors.New("oversized Samolet snapshot")
	}
	var snap downloader.SamoletSnapshot
	if err := json.Unmarshal(data, &snap); err != nil {
		return nil, err
	}
	return &snap, nil
}

func updateSamolet(ctx context.Context, path string, fetch func(context.Context) (*downloader.SamoletSnapshot, error)) error {
	prev := samoletPublished.Load()
	if prev == nil {
		var err error
		prev, err = readFeedCatalog(path, downloader.SamoletPrefix)
		if err != nil {
			return err
		}
		samoletPublished.Store(prev)
	}
	snap, err := fetch(ctx)
	if err != nil {
		return err
	}
	if snap == nil || snap.Count == 0 || snap.Count != len(snap.Flats) || snap.ObservedAt.IsZero() || snap.ObservedAt.After(time.Now().Add(time.Minute)) || snap.ObservedAt.Before(prev.GeneratedAt) {
		return errors.New("invalid or outdated Samolet snapshot")
	}
	if snap.ObservedAt.Equal(prev.GeneratedAt) {
		return nil
	}
	groups := map[string]*feedProject{}
	ids := map[int64]bool{}
	for _, f := range snap.Flats {
		slug, name := string(f.BlockSlug), string(f.BlockName)
		if !strings.HasPrefix(slug, downloader.SamoletPrefix) || name == "" || f.ID <= 0 || f.Price <= 0 || f.Area < 1 || f.Status != "free" || ids[f.ID] {
			return fmt.Errorf("invalid Samolet snapshot row %d", f.ID)
		}
		ids[f.ID] = true
		g := groups[slug]
		if g == nil {
			g = &feedProject{Name: name}
			groups[slug] = g
		}
		g.Flats = append(g.Flats, f)
	}
	next, msgs, newProjects := mergeFeedProjects(prev, groups, snap.ObservedAt, snap.ObservedAt, nil)
	return publishFeed(path, &samoletPublished, next, msgs, newProjects, "#NewSamoletProjects")
}

func runSamoletUpdates(ctx context.Context) {
	path := fmt.Sprintf("data/samolet_catalog_%s.json", util.GetEnvType().String())
	for ctx.Err() == nil {
		const delay = 20 * time.Minute
		if err := updateSamolet(ctx, path, fetchRussianSnapshot); err != nil && ctx.Err() == nil {
			log.Printf("Samolet via Russia: %v; next check in %s", err, delay)
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(delay):
		}
	}
}
