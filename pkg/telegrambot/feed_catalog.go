package telegrambot

import (
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"os"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/downloader"
	"github.com/georgri/pik_tg_bot/pkg/flatstorage"
	"github.com/georgri/pik_tg_bot/pkg/util"
)

type feedProject struct {
	Name string `json:"name"`
	flatstorage.MessageData
}

type feedCatalog struct {
	GeneratedAt time.Time               `json:"generated_at"`
	ImportedAt  time.Time               `json:"imported_at"`
	Projects    map[string]*feedProject `json:"projects"`
}

// Only the feed loop writes. Commands read the last complete generation, and
// copy a project's flats before the existing formatters sort or prune them.
var a101Published, samoletPublished atomic.Pointer[feedCatalog]

func readFeedCatalog(path, prefix string) (*feedCatalog, error) {
	data, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return &feedCatalog{}, nil
	}
	if err != nil {
		return nil, err
	}
	var catalog feedCatalog
	if err = json.Unmarshal(data, &catalog); err != nil {
		return nil, err
	}
	if catalog.GeneratedAt.IsZero() || len(catalog.Projects) == 0 {
		return nil, fmt.Errorf("empty catalog in %s", path)
	}
	for slug, p := range catalog.Projects {
		if !strings.HasPrefix(slug, prefix) || p == nil || p.Name == "" || len(p.Flats) == 0 || p.GetBlockSlug() != slug {
			return nil, fmt.Errorf("invalid project %q in %s", slug, path)
		}
	}
	return &catalog, nil
}

func (c *feedCatalog) blocks() BlockInfoMap {
	blocks := BlockInfoMap{}
	if c != nil {
		for slug, p := range c.Projects {
			blocks[slug] = BlockInfo{Slug: slug, Name: p.Name}
		}
	}
	return blocks
}

func (c *feedCatalog) project(slug string) *feedProject {
	if c == nil {
		return nil
	}
	return c.Projects[slug]
}

func publishedFeed(slug string) *atomic.Pointer[feedCatalog] {
	switch {
	case strings.HasPrefix(slug, a101Prefix):
		return &a101Published
	case strings.HasPrefix(slug, downloader.SamoletPrefix):
		return &samoletPublished
	default:
		return nil
	}
}

func feedProjectBySlug(slug string) *feedProject {
	if state := publishedFeed(slug); state != nil {
		return state.Load().project(slug)
	}
	return nil
}

// Return the timestamp of the same snapshot used for the copied flats.
func projectFlats(slug string) (*flatstorage.MessageData, time.Time, error) {
	now := time.Now()
	if state := publishedFeed(slug); state != nil {
		c := state.Load()
		p := c.project(slug)
		if p == nil {
			return nil, now, fmt.Errorf("unknown project %q", slug)
		}
		if state == &samoletPublished {
			now = c.GeneratedAt
		}
		return p.Copy(), now, nil
	}
	p, err := flatstorage.ReadFlatStorage(flatstorage.GetStorageFileNameByBlockSlug(slug))
	return p, now, err
}

func listedAt(slug string, f *flatstorage.Flat, asOf time.Time) bool {
	if strings.HasPrefix(slug, downloader.SamoletPrefix) {
		return f.Updated == asOf.Format(time.RFC3339)
	}
	return f.RecentlyUpdated(asOf)
}

// Only A101's first import has a preceding one-shot price snapshot.
func mergeFeedProjects(prev *feedCatalog, groups map[string]*feedProject, generation, observed time.Time, baseline *downloader.A101Snapshot) (*feedCatalog, map[string][]string, []BlockInfo) {
	next := &feedCatalog{GeneratedAt: generation, ImportedAt: observed, Projects: map[string]*feedProject{}}
	// Retain history for projects no longer advertised.
	for slug, p := range prev.Projects {
		next.Projects[slug] = p
	}
	messages := map[string][]string{}
	var newProjects []BlockInfo
	for slug, p := range groups {
		old := &flatstorage.MessageData{}
		if existing := prev.project(slug); existing != nil {
			old = existing.Copy()
		} else {
			newProjects = append(newProjects, BlockInfo{Name: p.Name, Slug: slug})
		}
		if baseline != nil {
			for _, f := range p.Flats {
				if o, ok := baseline.Offers[strconv.FormatInt(f.ID, 10)]; ok {
					f.Created = baseline.GeneratedAt.Format(time.RFC3339)
					f.Updated = f.Created
					f.Price = o.Price
					old.Flats = append(old.Flats, f)
				}
			}
		}
		p.CalcAveragePrices()
		if !prev.GeneratedAt.IsZero() {
			messages[slug] = flatstorage.FilterWithFlatStorageHelper(old, p.Copy())
		}
		p.MessageData = *flatstorage.MergeNewFlatsIntoOldAt(old, &p.MessageData, observed)
		next.Projects[slug] = p
	}
	if prev.GeneratedAt.IsZero() {
		newProjects = nil
	}
	return next, messages, newProjects
}

func publishFeed(path string, state *atomic.Pointer[feedCatalog], next *feedCatalog, messages map[string][]string, newProjects []BlockInfo, heading string) error {
	if err := util.WriteJSONAtomic(path, next); err != nil {
		return err
	}
	state.Store(next)
	log.Printf("imported %s: %d known projects, generation %s", path, len(next.Projects), next.GeneratedAt)
	if err := notifyNewBlocks(newProjects, heading); err != nil {
		return err
	}
	subscribers := map[string][]int64{}
	for _, ch := range currentChannels() {
		subscribers[ch.BlockSlug] = append(subscribers[ch.BlockSlug], ch.ChatID)
	}
	for slug, msgs := range messages {
		sendFlatUpdates(slug, subscribers[slug], msgs)
	}
	return nil
}
