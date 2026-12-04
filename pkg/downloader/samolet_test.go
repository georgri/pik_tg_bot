package downloader

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestFetchSamolet(t *testing.T) {
	const first = `{"id":467804,"status":"free","deal_type":"sale","url":"https://samolet.ru/project/bolshoe-yurlovo/flats/467804/","project":{"id":17,"name":"Большое Юрлово"},"price":{"price":4769044,"old_price":6532936},"layout":{"rooms":1,"area":22.2},"building":{"floor_number":11,"number":"4.1","estimated_settling_date":"2029-07-30"},"renovations":{"has_no_decoration":true}}`
	for _, kind := range []string{"complete", "denied", "partial", "duplicate", "count changed", "sold", "HTML", "zero"} {
		t.Run(kind, func(t *testing.T) {
			calls := 0
			server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.Query().Get("free") != "1" || r.URL.Query().Get("type") != "100000000" || r.URL.Query().Get("ordering") != "pk" {
					t.Error("wrong sale filters")
				}
				if r.URL.Query().Get("offset") != fmt.Sprint(calls) {
					t.Error("wrong page offset")
				}
				calls++
				if kind == "denied" {
					http.Error(w, "access denied", 401)
					return
				}
				if kind == "HTML" {
					fmt.Fprint(w, "<html></html>")
					return
				}
				if kind == "zero" {
					fmt.Fprint(w, `{"count":0,"results":[]}`)
					return
				}
				if calls == 1 {
					fmt.Fprintf(w, `{"count":2,"results":[%s]}`, first)
					return
				}
				if kind == "partial" {
					http.Error(w, "unavailable", 503)
					return
				}
				row := strings.ReplaceAll(first, "467804", "467805")
				row = strings.Replace(row, `"rooms":1`, `"rooms":0`, 1)
				count := 2
				switch kind {
				case "duplicate":
					row = first
				case "count changed":
					count = 3
				case "sold":
					row = strings.Replace(row, `"free"`, `"sold"`, 1)
				}
				fmt.Fprintf(w, `{"count":%d,"results":[%s]}`, count, row)
			}))
			defer server.Close()
			s, err := FetchSamolet(context.Background(), server.Client(), server.URL)
			if kind != "complete" {
				if err == nil || s != nil {
					t.Fatalf("published invalid %s selection", kind)
				}
				if kind == "denied" && !errors.Is(err, ErrSamoletAccess) {
					t.Fatal(err)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			f := s.Flats[0]
			if s.Count != 2 || f.Price != 4769044 || f.BlockSlug != "samolet_17" || f.Floor != 11 || f.SettlementDate != "2029-07-30" || f.FinishLabel != "без отделки" || s.Flats[1].Rooms != -1 {
				t.Fatalf("incorrect offers: %+v", s)
			}
		})
	}
}
