package downloader

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/flatstorage"
	"github.com/georgri/pik_tg_bot/pkg/util"
)

// The Moscow/Moscow Oblast apartment selection on samolet.ru uses these filters.
const SamoletAPI = "https://samolet.ru/backend/api/v3/flats/"
const SamoletPrefix = "samolet_"

var ErrSamoletAccess = errors.New("Samolet API access denied")

type SamoletSnapshot struct {
	ObservedAt time.Time          `json:"observed_at"`
	Count      int                `json:"count"`
	Flats      []flatstorage.Flat `json:"flats"`
}

type samoletOffer struct {
	ID          int64
	URL, Status string
	Project     struct {
		ID   int64
		Name string
	}
	Price  struct{ Price int64 }
	Layout struct {
		Area  float64
		Rooms *int8
	}
	Building struct {
		Number  string
		Floor   int64  `json:"floor_number"`
		Settled bool   `json:"is_settled"`
		Date    string `json:"estimated_settling_date"`
	}
	Renovations struct {
		None     bool `json:"has_no_decoration"`
		Black    bool `json:"has_black_box_decoration"`
		Pre      bool `json:"has_pre_finish_decoration"`
		Standard bool `json:"has_standard_decoration"`
		Upgraded bool `json:"has_upgraded_decoration"`
		Optional bool `json:"has_optional_decoration"`
	}
}

func (o *samoletOffer) flat() (flatstorage.Flat, error) {
	u, err := url.Parse(o.URL)
	id := strconv.FormatInt(o.ID, 10)
	name := util.SingleLine(o.Project.Name)
	if err != nil || u.Scheme != "https" || u.Host != "samolet.ru" || u.User != nil || !strings.HasSuffix(strings.TrimSuffix(u.Path, "/"), "/flats/"+id) ||
		o.ID <= 0 || o.Project.ID <= 0 || name == "" || o.Status != "free" || o.Price.Price <= 0 || o.Layout.Area < 1 {
		return flatstorage.Flat{}, fmt.Errorf("invalid active Samolet offer %d", o.ID)
	}
	var rooms int8
	if o.Layout.Rooms != nil {
		rooms = *o.Layout.Rooms
		if rooms == 0 {
			rooms = -1
		}
	}
	label, kind := "отделка не указана", int8(0)
	r := o.Renovations
	switch {
	case r.Upgraded:
		label, kind = "улучшенная отделка", 1
	case r.Standard:
		label, kind = "чистовая отделка", 1
	case r.Pre:
		label, kind = "предчистовая отделка", 2
	case r.Black:
		label, kind = "черновая отделка", 3
	case r.None:
		label, kind = "без отделки", 3
	case r.Optional:
		label = "отделка на выбор"
	}
	date := "unknown"
	if o.Building.Settled {
		date = ""
	} else if _, err := time.Parse("2006-01-02", o.Building.Date); err == nil {
		date = o.Building.Date
	}
	return flatstorage.Flat{ID: o.ID, BlockSlug: flatstorage.NullString(SamoletPrefix + strconv.FormatInt(o.Project.ID, 10)), BlockName: flatstorage.NullString(name),
		ListingURL: u.String(), Price: o.Price.Price, Rooms: rooms, Area: o.Layout.Area, Floor: o.Building.Floor, BulkName: flatstorage.NullString(util.SingleLine(o.Building.Number)),
		SettlementDate: flatstorage.NullString(date), FinishType: kind, FinishLabel: label, Status: "free"}, nil
}

func FetchSamolet(ctx context.Context, client *http.Client, endpoint string) (*SamoletSnapshot, error) {
	const pageSize = 100
	u, err := url.Parse(endpoint)
	if err != nil {
		return nil, err
	}
	out := &SamoletSnapshot{}
	seen := map[int64]bool{}
	for {
		q := url.Values{"free": {"1"}, "type": {"100000000"}, "ordering": {"pk"}, "limit": {strconv.Itoa(pageSize)}, "offset": {strconv.Itoa(len(out.Flats))}}
		u.RawQuery = q.Encode()
		req, err := http.NewRequestWithContext(ctx, "GET", u.String(), nil)
		if err != nil {
			return nil, err
		}
		req.Header.Set("Accept", "application/json")
		res, err := client.Do(req)
		if err != nil {
			return nil, err
		}
		if res.StatusCode != http.StatusOK {
			res.Body.Close()
			if res.StatusCode == 401 || res.StatusCode == 403 {
				return nil, fmt.Errorf("%w: HTTP %d", ErrSamoletAccess, res.StatusCode)
			}
			return nil, fmt.Errorf("Samolet API HTTP %d", res.StatusCode)
		}
		var page struct {
			Count   int
			Results []samoletOffer
		}
		// Read one bounded JSON document and reject truncated/trailing data.
		const maxPage = 8 << 20
		body, err := io.ReadAll(io.LimitReader(res.Body, maxPage+1))
		res.Body.Close()
		if err != nil {
			return nil, err
		}
		if len(body) > maxPage {
			return nil, fmt.Errorf("oversized Samolet page")
		}
		if err := json.Unmarshal(body, &page); err != nil {
			return nil, fmt.Errorf("Samolet offset %d: %w", len(out.Flats), err)
		}
		if len(out.Flats) == 0 {
			out.Count = page.Count
		}
		if out.Count <= 0 || out.Count > 100000 || page.Count != out.Count || len(page.Results) == 0 || len(out.Flats)+len(page.Results) > out.Count {
			return nil, fmt.Errorf("incomplete or changing Samolet selection at offset %d (count %d)", len(out.Flats), page.Count)
		}
		for _, offer := range page.Results {
			f, err := offer.flat()
			if err != nil {
				return nil, err
			}
			if seen[f.ID] {
				return nil, fmt.Errorf("duplicate Samolet offer %d", f.ID)
			}
			seen[f.ID] = true
			out.Flats = append(out.Flats, f)
		}
		if len(out.Flats) == out.Count {
			out.ObservedAt = time.Now().UTC().Truncate(time.Second)
			return out, nil
		}
	}
}
