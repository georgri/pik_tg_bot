package telegrambot

import (
	"regexp"
	"strings"
	"unicode/utf8"
)

const (
	messageCharLimit = 4096
	messageLinkLimit = 100
)

// Telegram counts the text after parsing HTML. Keep the original markup for
// sending, including escaped characters in link labels and URLs in attributes.
var (
	messageTag    = regexp.MustCompile(`(?i)^<(/?)(a|b|strong|i|em|u|ins|s|strike|del|span|tg-spoiler|tg-emoji|pre|code|blockquote)(?:\s+(?:[^>"']|"[^"]*"|'[^']*')*)?>`)
	messageEntity = regexp.MustCompile(`^&(?:amp|lt|gt|quot|#[0-9]+|#[xX][0-9a-fA-F]+);`)
)

type openMessageTag struct {
	markup string
	name   string
}

func SplitTextIntoSendableChunks(text string) []string {
	var chunks []string
	for text != "" {
		chunk, rest := nextMessageChunk(text)
		chunks = append(chunks, chunk)
		text = rest
	}
	return chunks
}

func nextMessageChunk(text string) (string, string) {
	var open []openMessageTag
	var chars, links, pos int
	lastNewline := -1

	for pos < len(text) {
		if text[pos] == '<' {
			tag := messageTag.FindStringSubmatch(text[pos:])
			if tag != nil {
				name := strings.ToLower(tag[2])
				if tag[1] == "/" {
					if len(open) > 0 && open[len(open)-1].name == name {
						open = open[:len(open)-1]
					}
				} else {
					if chars == messageCharLimit || (name == "a" && links == messageLinkLimit) {
						break
					}
					open = append(open, openMessageTag{markup: tag[0], name: name})
					if name == "a" {
						links++
					}
				}
				pos += len(tag[0])
				continue
			}
		}

		// Prefer a complete row, even if the newline itself would overflow.
		if text[pos] == '\n' && len(open) == 0 && pos > 0 {
			lastNewline = pos
		}
		if chars == messageCharLimit {
			break
		}

		_, size := utf8.DecodeRuneInString(text[pos:])
		if text[pos] == '&' {
			if entity := messageEntity.FindString(text[pos:]); entity != "" {
				size = len(entity)
			}
		}
		pos += size
		chars++
	}

	if pos == len(text) {
		return text, ""
	}
	if lastNewline >= 0 {
		return text[:lastNewline], text[lastNewline+1:]
	}

	// A single line can exceed the limit. Reopen any formatting around the
	// remaining text so that both messages can be parsed independently.
	if len(open) == 0 {
		return text[:pos], text[pos:]
	}
	var closeTags, reopenTags strings.Builder
	for i, tag := range open {
		reopenTags.WriteString(tag.markup)
		closeTags.WriteString("</" + open[len(open)-1-i].name + ">")
	}
	return text[:pos] + closeTags.String(), reopenTags.String() + text[pos:]
}
