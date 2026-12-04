package telegrambot

import (
	"reflect"
	"strings"
	"testing"
)

func TestSplitTextIntoSendableChunks(t *testing.T) {
	full := strings.Repeat("я", 4096)
	link := `<a href="https://a101.ru/kvartiry/42?x=1&amp;y=2">`
	label := "🏠&amp;&lt;а&gt;&quot;&#39;&#x1F512;" // eight visible characters
	exact := strings.Repeat("я", 4088) + link + label + "</a>"
	fullLinked := link + "<b>" + full + "</b></a>"
	shortLink := link + "ЖК</a>"
	hundredLinks := strings.Repeat(shortLink, 100)
	row := strings.Repeat("Ж", 2048)
	exactRows := row + "\n" + strings.Repeat("Ж", 2047)
	for _, test := range []struct {
		name string
		text string
		want []string
	}{
		{"empty", "", nil},
		{"exact", full, []string{full}},
		{"overflow", full + "ю", []string{full, "ю"}},
		{"markup and entities", exact, []string{exact}},
		{"overflow after markup", exact + "!", []string{exact, "!"}},
		{"overflow at newline", full + "\nквартира", []string{full, "квартира"}},
		{"exact with newline", exactRows, []string{exactRows}},
		{"preserve rows", row + "\n" + row, []string{row, row}},
		{"oversized link", link + "<b>" + full + "&amp;</b></a>", []string{fullLinked, link + "<b>&amp;</b></a>"}},
		{"link limit", hundredLinks + shortLink, []string{hundredLinks, shortLink}},
		{"keep links on same row", strings.Repeat(shortLink, 99) + "\n" + shortLink + shortLink,
			[]string{strings.Repeat(shortLink, 99), shortLink + shortLink}},
	} {
		t.Run(test.name, func(t *testing.T) {
			got := SplitTextIntoSendableChunks(test.text)
			if !reflect.DeepEqual(got, test.want) {
				t.Fatalf("got %d chunks, want %d with original text and formatting", len(got), len(test.want))
			}
		})
	}
}
