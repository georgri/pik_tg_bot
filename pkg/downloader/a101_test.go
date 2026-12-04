package downloader

import (
	"context"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

const a101Header = `<?xml version="1.0"?><realty-feed xmlns="` + a101Namespace + `"><generation-date>2026-12-03T13:11:38.339128+03:00</generation-date>`
const a101Entry = `<offer internal-id="40698"><type>продажа</type><property-type>жилая</property-type><category>квартира</category><url>https://a101.ru/kvartiry/40698</url><price><value>19645812</value><currency>RUR</currency></price><building-name>Дзен-кварталы</building-name><renovation>
   черновая&#x20;    отделка
</renovation><building-section>  7.1  </building-section><area><value>56.4</value></area><location><region>Москва</region></location></offer>`
const a101End = `</realty-feed>`

func TestParseA101(t *testing.T) {
	other := strings.Replace(a101Entry, "квартира", "гараж", 1)
	spb := strings.ReplaceAll(a101Entry, "40698", "41959")
	spb = strings.Replace(spb, "https://a101.ru", "https://spb.a101.ru", 1)
	got, err := parseA101(strings.NewReader(a101Header+a101Entry+other+spb+a101End), time.Time{})
	if err != nil {
		t.Fatal(err)
	}
	want := A101Offer{
		ID: "40698", Project: "Дзен-кварталы", URL: "https://a101.ru/kvartiry/40698",
		Price: 19645812, Area: 56.4, Region: "Москва", Renovation: "черновая отделка", Section: "7.1",
	}
	if len(got.Offers) != 2 || got.Offers["41959"].URL != "https://spb.a101.ru/kvartiry/41959" || got.Offers["40698"] != want || got.GeneratedAt.IsZero() {
		t.Fatalf("unexpected snapshot: %+v", got)
	}
}

func TestParseA101RejectsInvalidSnapshot(t *testing.T) {
	for name, input := range map[string]string{
		"html":       "<html/>",
		"truncated":  a101Header + a101Entry,
		"trailing":   a101Header + a101Entry + a101End + "<extra/>",
		"empty":      a101Header + a101End,
		"duplicate":  a101Header + a101Entry + a101Entry + a101End,
		"bad price":  a101Header + strings.Replace(a101Entry, "19645812", "0", 1) + a101End,
		"unsafe URL": a101Header + strings.Replace(a101Entry, "https://a101.ru", "https://example.com", 1) + a101End,
	} {
		t.Run(name, func(t *testing.T) {
			got, err := parseA101(strings.NewReader(input), time.Time{})
			if err == nil || len(got.Offers) != 0 {
				t.Fatalf("got %+v, %v; want error with no offers", got, err)
			}
		})
	}
}

func TestFetchA101(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodGet || r.Header.Get("Accept") == "" {
			t.Errorf("unexpected request: %s %v", r.Method, r.Header)
		}
		if r.URL.Path != "/feed" {
			http.Error(w, "unavailable", http.StatusServiceUnavailable)
			return
		}
		w.Header().Set("Content-Type", "application/xml")
		fmt.Fprint(w, a101Header+a101Entry+a101End)
	}))
	defer server.Close()
	got, err := fetchA101(context.Background(), server.Client(), server.URL+"/feed", time.Time{})
	if err != nil || len(got.Offers) != 1 {
		t.Fatalf("got %+v, %v", got, err)
	}
	if _, err := fetchA101(context.Background(), server.Client(), server.URL+"/missing", time.Time{}); err == nil || !strings.Contains(err.Error(), "503") {
		t.Fatalf("expected an HTTP 503 error, got %v", err)
	}
}

func TestA101UnchangedFeedSkipsOfferBody(t *testing.T) {
	date, err := time.Parse(time.RFC3339, "2026-12-03T13:11:38.339128+03:00")
	if err != nil {
		t.Fatal(err)
	}
	// The reader ends before the first apartment, like a connection closed
	// after matching the date against a previously validated snapshot.
	got, err := parseA101(strings.NewReader(a101Header), date)
	if err != nil || !got.GeneratedAt.Equal(date) || got.Offers != nil {
		t.Fatalf("expected unchanged: %+v %v", got, err)
	}
	if _, err = parseA101(strings.NewReader(a101Header), date.Add(-time.Hour)); err == nil {
		t.Fatal("accepted incomplete newer generation")
	}
}
