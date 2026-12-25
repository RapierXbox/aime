package encode

import (
	"sort"
	"strings"
	"unicode"
	"unicode/utf8"

	"golang.org/x/text/unicode/norm"
)

// the parts of the onnx backend that need neither cgo nor a model, so they are tested everywhere

// bertNormalizer is the "normalizer" block of a bert tokenizer.json
type bertNormalizer struct {
	Type         string `json:"type"`
	CleanText    bool   `json:"clean_text"`
	ChineseChars bool   `json:"handle_chinese_chars"`
	StripAccents *bool  `json:"strip_accents"` // null means the same as lowercase
	Lowercase    bool   `json:"lowercase"`
}

// normalize replaces the normalizer of the tokenizer library. that one reads strip_accents=null
// as false and never decomposes, so every word with an umlaut ended up as [UNK]
func (n bertNormalizer) normalize(text string) string {
	strip := n.Lowercase
	if n.StripAccents != nil {
		strip = *n.StripAccents
	}
	if strip {
		text = norm.NFD.String(text) // ü -> u + combining dots, the dots are dropped below
	}
	var b strings.Builder
	b.Grow(len(text))
	for _, r := range text {
		if n.CleanText {
			switch {
			case r == '\t' || r == '\n' || r == '\r':
				r = ' '
			case r == 0 || r == utf8.RuneError || unicode.Is(unicode.C, r):
				continue
			case unicode.IsSpace(r):
				r = ' '
			}
		}
		if strip && unicode.Is(unicode.Mn, r) {
			continue
		}
		if n.Lowercase {
			r = unicode.ToLower(r)
		}
		if n.ChineseChars && isCJK(r) {
			b.WriteByte(' ')
			b.WriteRune(r)
			b.WriteByte(' ')
			continue
		}
		b.WriteRune(r)
	}
	return b.String()
}

// spmNormalize does what the precompiled charsmap of sentencepiece models (xlm-r) does: nfkc, no control
// characters, every kind of space as one plain space. the tokenizer library panics in that step on
// ordinary text like "a\r\nb"
func spmNormalize(text string) string {
	var b strings.Builder
	b.Grow(len(text))
	space := false
	for _, r := range norm.NFKC.String(text) {
		switch {
		case unicode.IsSpace(r), r >= 0x200B && r <= 0x200F, r == 0x2581, r == 0xFEFF, r == utf8.RuneError:
			if !space {
				b.WriteByte(' ')
			}
			space = true
			continue
		case unicode.IsControl(r):
			continue
		}
		space = false
		b.WriteRune(r)
	}
	return b.String()
}

// the ranges bert uses, kana and hangul are not part of it
func isCJK(r rune) bool {
	return r >= 0x4E00 && r <= 0x9FFF || r >= 0x3400 && r <= 0x4DBF || r >= 0xF900 && r <= 0xFAFF ||
		r >= 0x20000 && r <= 0x2A6DF || r >= 0x2A700 && r <= 0x2CEAF || r >= 0x2F800 && r <= 0x2FA1F
}

// nextChunk cuts text at the first space behind n bytes, so words stay whole. the library needs minutes
// for a few kb without a space (encoded data, chinese with xlm-r) and cannot be stopped, so without a
// space it is cut behind 2n bytes
func nextChunk(text string, n int) (chunk, rest string) {
	if len(text) <= n {
		return text, ""
	}
	end := min(len(text), 2*n)
	if i := strings.IndexFunc(text[n:end], unicode.IsSpace); i >= 0 {
		return text[:n+i], strings.TrimLeftFunc(text[n+i:], unicode.IsSpace)
	}
	if end == len(text) {
		return text, ""
	}
	for end > n && !utf8.RuneStart(text[end]) {
		end--
	}
	return text[:end], text[end:]
}

// truncatePair shortens the longer side first until both fit into limit tokens, the first one on a tie
func truncatePair(first, second, limit int) (int, int) {
	for first+second > limit {
		if first >= second {
			first--
		} else {
			second--
		}
	}
	return first, second
}

// planBatches groups rows of similar length: a short text next to a 512 token one would be padded
// to 512 as well, and attention memory grows with rows * length^2. a batch holds at most maxTokens
// including padding. returns row indexes, longest first
func planBatches(lens []int, maxTokens int) [][]int {
	order := make([]int, len(lens))
	for i := range order {
		order[i] = i
	}
	sort.SliceStable(order, func(a, b int) bool { return lens[order[a]] > lens[order[b]] })

	var out [][]int
	for len(order) > 0 {
		longest := max(1, lens[order[0]])
		n := 1
		for n < len(order) && (n+1)*longest <= maxTokens && 2*lens[order[n]] >= longest {
			n++
		}
		out = append(out, order[:n])
		order = order[n:]
	}
	return out
}
