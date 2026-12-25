package encode

import (
	"reflect"
	"slices"
	"strings"
	"testing"
	"unicode/utf8"
)

func TestBertNormalize(t *testing.T) {
	yes, no := true, false
	uncased := bertNormalizer{CleanText: true, ChineseChars: true, Lowercase: true} // what bge and MiniLM ship
	keep := uncased
	keep.StripAccents = &no
	cased := bertNormalizer{CleanText: true, StripAccents: &yes}
	for _, tc := range []struct {
		cfg      bertNormalizer
		in, want string
	}{
		{uncased, "Überweisung für Müller", "uberweisung fur muller"},
		{uncased, "Café déjà vu, Straße", "cafe deja vu, straße"},
		{uncased, "a\tb\nc\rd", "a b c d"},
		{uncased, "a\x00b\x01c", "abc"},
		{uncased, "zero" + string(rune(0x200B)) + "width", "zerowidth"},
		{uncased, "no" + string(rune(0xA0)) + "break", "no break"},
		{uncased, "ab" + string(rune(0x4F60)) + "cd", "ab " + string(rune(0x4F60)) + " cd"},
		{keep, "Über", "über"},
		{cased, "Über", "Uber"},
	} {
		if got := tc.cfg.normalize(tc.in); got != tc.want {
			t.Errorf("normalize(%q) = %q, want %q", tc.in, got, tc.want)
		}
	}
}

func TestSpmNormalize(t *testing.T) {
	for in, want := range map[string]string{
		"a\r\nb":        "a b",
		"\n\n a  b":     " a b",
		"Grüße, Straße": "Grüße, Straße",
		"u" + string(rune(0x308)) + " " + string(rune(0xFB01)) + "n": "ü fin",
		"a" + string(rune(0x200B)) + "b\x01c" + string(rune(0xA0)):   "a bc ",
	} {
		if got := spmNormalize(in); got != want {
			t.Errorf("spmNormalize(%q) = %q, want %q", in, got, want)
		}
	}
}

func TestNextChunkKeepsWordsWhole(t *testing.T) {
	text := strings.Repeat("Grüße aus Köln ", 100) + strings.Repeat("x", 80)
	var words []string
	for rest := text; rest != ""; {
		var chunk string
		chunk, rest = nextChunk(rest, 50)
		words = append(words, strings.Fields(chunk)...)
	}
	if want := strings.Fields(text); !slices.Equal(words, want) {
		t.Errorf("got %d words back, want %d", len(words), len(want))
	}
}

func TestNextChunkCutsTextWithoutSpaces(t *testing.T) {
	for _, text := range []string{strings.Repeat("a", 1000), strings.Repeat("中文", 200), strings.Repeat("a", 1000) + " end"} {
		var got strings.Builder
		for rest := text; rest != ""; {
			var chunk string
			chunk, rest = nextChunk(rest, 50)
			if len(chunk) > 100 || !utf8.ValidString(chunk) {
				t.Fatalf("chunk of %d bytes, valid utf8 %v", len(chunk), utf8.ValidString(chunk))
			}
			got.WriteString(chunk)
		}
		if want := strings.ReplaceAll(text, " ", ""); strings.ReplaceAll(got.String(), " ", "") != want {
			t.Errorf("got %d bytes back, want %d", got.Len(), len(want))
		}
	}
}

func TestTruncatePair(t *testing.T) {
	for _, tc := range []struct{ a, b, limit, wantA, wantB int }{
		{10, 20, 509, 10, 20},
		{10, 1000, 509, 10, 499},
		{1000, 10, 509, 499, 10},
		{400, 300, 509, 254, 255},
		{0, 1000, 509, 0, 509},
	} {
		if a, b := truncatePair(tc.a, tc.b, tc.limit); a != tc.wantA || b != tc.wantB {
			t.Errorf("truncatePair(%d, %d, %d) = %d, %d, want %d, %d", tc.a, tc.b, tc.limit, a, b, tc.wantA, tc.wantB)
		}
	}
}

func TestPlanBatches(t *testing.T) {
	lens := make([]int, 64)
	for i := range lens {
		lens[i] = 9
	}
	lens[5], lens[40] = 512, 300
	plan := planBatches(lens, 4096)

	var seen []int
	padded := 0
	for _, pick := range plan {
		longest := 0
		for _, i := range pick {
			longest = max(longest, lens[i])
		}
		if n := longest * len(pick); n > 4096 {
			t.Errorf("batch of %d tokens", n)
		}
		padded += longest * len(pick)
		seen = append(seen, pick...)
	}
	slices.Sort(seen)
	for i, r := range seen {
		if i != r {
			t.Fatalf("rows are missing or doubled: %v", seen)
		}
	}
	if len(seen) != len(lens) || padded > 2000 {
		t.Errorf("%d rows, %d tokens with padding; one batch would be %d", len(seen), padded, 64*512)
	}

	if got := planBatches([]int{5000, 1}, 4096); !reflect.DeepEqual(got, [][]int{{0}, {1}}) {
		t.Errorf("a row over the limit gets its own batch, got %v", got)
	}
	if got := planBatches(nil, 4096); len(got) != 0 {
		t.Errorf("no rows: %v", got)
	}
}
