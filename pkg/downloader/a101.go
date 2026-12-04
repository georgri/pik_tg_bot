package downloader

import (
	"context"
	"encoding/xml"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"

	"github.com/georgri/pik_tg_bot/pkg/util"
)

const A101FeedURL = "https://cdn.a101.ru/feeds/yandex/"

const a101Namespace = "http://webmaster.yandex.ru/schemas/feed/realty/2010-06"
const maxA101Feed = 96 << 20 // The live feed is about 35 MB before compression.

var a101Client = &http.Client{Timeout: 2 * time.Minute}

type A101Offer struct {
	ID           string  `json:"id"`
	Project      string  `json:"project"`
	URL          string  `json:"url"`
	Price        int64   `json:"price_rub"`
	Area         float64 `json:"area_m2,omitempty"`
	Region       string  `json:"region,omitempty"`
	ProjectID    int64   `json:"project_id,omitempty"`
	Rooms        int8    `json:"rooms,omitempty"`
	Floor        int64   `json:"floor,omitempty"`
	Section      string  `json:"section,omitempty"`
	Renovation   string  `json:"renovation,omitempty"`
	Ready        bool    `json:"ready,omitempty"`
	ReadyYear    int     `json:"ready_year,omitempty"`
	ReadyQuarter string  `json:"ready_quarter,omitempty"`
}

type A101Snapshot struct {
	GeneratedAt time.Time            `json:"generated_at"`
	Offers      map[string]A101Offer `json:"offers"`
}

type a101XMLOffer struct {
	ID           string  `xml:"internal-id,attr"`
	Type         string  `xml:"type"`
	PropertyType string  `xml:"property-type"`
	Category     string  `xml:"category"`
	Project      string  `xml:"building-name"`
	URL          string  `xml:"url"`
	Price        string  `xml:"price>value"`
	Currency     string  `xml:"price>currency"`
	Area         float64 `xml:"area>value"`
	Region       string  `xml:"location>region"`
	ProjectID    int64   `xml:"yandex-building-id"`
	Rooms        int8    `xml:"rooms"`
	Floor        int64   `xml:"floor"`
	Section      string  `xml:"building-section"`
	Renovation   string  `xml:"renovation"`
	Ready        bool    `xml:"is-building-ready"`
	ReadyYear    int     `xml:"building-ready-year"`
	ReadyQuarter string  `xml:"building-ready-quarter"`
}

// FetchA101 reads a full snapshot of residential apartments for sale.
// It uses a separate timeout and does not apply the PIK JSON retry logic.
func FetchA101(ctx context.Context) (A101Snapshot, error) {
	return FetchA101Since(ctx, time.Time{})
}

// FetchA101Since stops reading the feed when its generation date matches a
// previously imported snapshot. A nil Offers map denotes that exact match.
func FetchA101Since(ctx context.Context, previous time.Time) (A101Snapshot, error) {
	return fetchA101(ctx, a101Client, A101FeedURL, previous)
}

func fetchA101(ctx context.Context, client *http.Client, endpoint string, previous time.Time) (A101Snapshot, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return A101Snapshot{}, err
	}
	req.Header.Set("Accept", "application/xml, text/xml")
	resp, err := client.Do(req)
	if err != nil {
		return A101Snapshot{}, fmt.Errorf("download A101 feed: %w", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return A101Snapshot{}, fmt.Errorf("A101 feed: HTTP %s", resp.Status)
	}
	if resp.ContentLength > maxA101Feed {
		return A101Snapshot{}, fmt.Errorf("A101 feed exceeds %d bytes", maxA101Feed)
	}
	body := &io.LimitedReader{R: resp.Body, N: maxA101Feed + 1}
	snapshot, err := parseA101(body, previous)
	if body.N == 0 {
		return A101Snapshot{}, fmt.Errorf("A101 feed exceeds %d bytes", maxA101Feed)
	}
	return snapshot, err
}

func parseA101(r io.Reader, previous time.Time) (A101Snapshot, error) {
	d := xml.NewDecoder(r)
	snapshot := A101Snapshot{Offers: make(map[string]A101Offer)}
	root := xml.Name{Space: a101Namespace, Local: "realty-feed"}
	opened, closed := false, false
	for {
		token, err := d.Token()
		if err == io.EOF {
			break
		}
		if err != nil {
			return A101Snapshot{}, fmt.Errorf("parse A101 feed: %w", err)
		}
		switch element := token.(type) {
		case xml.CharData:
			if strings.TrimSpace(string(element)) != "" {
				return A101Snapshot{}, fmt.Errorf("unexpected text in A101 feed")
			}
		case xml.StartElement:
			if !opened {
				if element.Name != root {
					return A101Snapshot{}, fmt.Errorf("unexpected A101 feed root: %v", element.Name)
				}
				opened = true
				continue
			}
			if closed {
				return A101Snapshot{}, fmt.Errorf("unexpected element after A101 feed")
			}
			if element.Name.Space != a101Namespace {
				if err := d.Skip(); err != nil {
					return A101Snapshot{}, err
				}
				continue
			}
			switch element.Name.Local {
			case "generation-date":
				var value string
				if err := d.DecodeElement(&value, &element); err != nil {
					return A101Snapshot{}, err
				}
				if !snapshot.GeneratedAt.IsZero() {
					return A101Snapshot{}, fmt.Errorf("duplicate A101 generation date")
				}
				snapshot.GeneratedAt, err = time.Parse(time.RFC3339, strings.TrimSpace(value))
				if err != nil {
					return A101Snapshot{}, fmt.Errorf("A101 generation date: %w", err)
				}
				if !previous.IsZero() && snapshot.GeneratedAt.Equal(previous) {
					return A101Snapshot{GeneratedAt: previous}, nil
				}
			case "offer":
				var offer a101XMLOffer
				if err := d.DecodeElement(&offer, &element); err != nil {
					return A101Snapshot{}, fmt.Errorf("decode A101 offer: %w", err)
				}
				if offer.Type != "продажа" || offer.PropertyType != "жилая" || offer.Category != "квартира" {
					continue
				}
				id, project := strings.TrimSpace(offer.ID), util.SingleLine(offer.Project)
				rawURL := strings.TrimSpace(offer.URL)
				link, linkErr := url.Parse(rawURL)
				price, priceErr := strconv.ParseInt(strings.TrimSpace(offer.Price), 10, 64)
				if id == "" || project == "" || linkErr != nil || link.Scheme != "https" ||
					(link.Hostname() != "a101.ru" && link.Hostname() != "spb.a101.ru") || link.User != nil || priceErr != nil || price <= 0 ||
					(offer.Currency != "RUR" && offer.Currency != "RUB") {
					return A101Snapshot{}, fmt.Errorf("invalid A101 apartment offer %q", id)
				}
				if _, exists := snapshot.Offers[id]; exists {
					return A101Snapshot{}, fmt.Errorf("duplicate A101 apartment ID %q", id)
				}
				snapshot.Offers[id] = A101Offer{
					ID: id, Project: project, URL: rawURL, Price: price, Area: offer.Area, Region: strings.TrimSpace(offer.Region),
					ProjectID: offer.ProjectID, Rooms: offer.Rooms, Floor: offer.Floor, Section: util.SingleLine(offer.Section),
					Renovation: util.SingleLine(offer.Renovation), Ready: offer.Ready, ReadyYear: offer.ReadyYear, ReadyQuarter: strings.TrimSpace(offer.ReadyQuarter),
				}
			default:
				if err := d.Skip(); err != nil {
					return A101Snapshot{}, err
				}
			}
		case xml.EndElement:
			closed = element.Name == root
		}
	}
	if !closed || snapshot.GeneratedAt.IsZero() || len(snapshot.Offers) == 0 {
		return A101Snapshot{}, fmt.Errorf("incomplete or empty A101 apartment feed")
	}
	return snapshot, nil
}
