package encode

import (
	"encoding/json"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"
)

// testTokenizer knows a few letters, the bytes of ü and 🎉, "ab", "abc" and "▁a"
func testTokenizer(t *testing.T, change func(model map[string]any)) (*tokenizer, error) {
	t.Helper()
	vocab := map[string]int{}
	for i, tok := range []string{
		"<pad>", "<eos>", "<bos>", "<unk>", "<mask>", "\n", "\n\n", "▁", "a", "b", "c", "ab", "abc", "▁a",
		"<0xC3>", "<0xBC>", "<0xF0>", "<0x9F>", "<0x8E>", "<0x89>",
	} {
		vocab[tok] = i
	}
	model := map[string]any{
		"type": "BPE", "unk_token": "<unk>", "fuse_unk": true, "byte_fallback": true, "vocab": vocab,
		"merges": [][]string{{"a", "b"}, {"ab", "c"}, {"▁", "a"}},
	}
	if change != nil {
		change(model)
	}
	added := []map[string]any{}
	for _, tok := range []string{"<pad>", "<eos>", "<bos>", "<unk>", "<mask>", "\n", "\n\n"} {
		added = append(added, map[string]any{"id": vocab[tok], "content": tok, "lstrip": tok == "<mask>"})
	}
	special := func(id string) map[string]any { return map[string]any{"SpecialToken": map[string]any{"id": id}} }
	text := func(id string) map[string]any { return map[string]any{"Sequence": map[string]any{"id": id}} }
	raw, err := json.Marshal(map[string]any{
		"added_tokens":  added,
		"normalizer":    map[string]any{"type": "Replace", "pattern": map[string]any{"String": " "}, "content": "▁"},
		"pre_tokenizer": map[string]any{"type": "Metaspace", "replacement": "▁", "prepend_scheme": "always", "split": true},
		"post_processor": map[string]any{
			"type":   "TemplateProcessing",
			"single": []any{special("<bos>"), text("A"), special("<eos>")},
			"pair":   []any{special("<bos>"), text("A"), special("<eos>"), text("B"), special("<eos>")},
			"special_tokens": map[string]any{
				"<bos>": map[string]any{"ids": []int{vocab["<bos>"]}}, "<eos>": map[string]any{"ids": []int{vocab["<eos>"]}},
			},
		},
		"model": model,
	})
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "tokenizer.json")
	if err := os.WriteFile(path, raw, 0o600); err != nil {
		t.Fatal(err)
	}
	return tokenizerCache{}.load(path)
}

func TestTokenize(t *testing.T) {
	tk, err := testTokenizer(t, nil)
	if err != nil {
		t.Fatal(err)
	}
	for in, want := range map[string]string{
		"abc":          "▁ abc",   // the first merge wins over the one with ▁
		"ac":           "▁a c",    //
		"a  a":         "▁a ▁ ▁a", // every space counts
		"abc\nabc":     "▁ abc \n ▁ abc",
		"a\n\n\na":     "▁a \n\n \n ▁a", // longest added token first
		"ü🎉":           "▁ <0xC3> <0xBC> <0xF0> <0x9F> <0x8E> <0x89>",
		"xyzaxx":       "▁ <unk> a <unk>", // unknown ones in a row are one
		"a <mask> a":   "▁a <mask> ▁a",
		"":             "",
		" ":            "▁",
		"\n":           "\n",
		"<bos>a<eos> ": "<bos> ▁a <eos> ▁",
	} {
		names := map[int64]string{}
		for tok, id := range tk.vocab {
			names[int64(id)] = tok
		}
		var got []string
		for _, id := range tk.tokenize(in, 100) {
			got = append(got, names[id])
		}
		if s := strings.Join(got, " "); s != want {
			t.Errorf("tokenize(%q) = %q, want %q", in, s, want)
		}
	}
	if got := tk.tokenize(strings.Repeat("abc ", 50), 7); len(got) != 7 {
		t.Errorf("got %d tokens with a limit of 7", len(got))
	}
	if f := tk.frame; !slices.Equal(f.pre, []int64{2}) || !slices.Equal(f.end, []int64{1}) || !slices.Equal(f.mid, []int64{1}) || !slices.Equal(f.pairEnd, []int64{1}) {
		t.Errorf("frame is %v", f)
	}
}

func TestLongWordStaysFast(t *testing.T) {
	tk, err := testTokenizer(t, nil)
	if err != nil {
		t.Fatal(err)
	}
	start := time.Now()
	if got := tk.tokenize(strings.Repeat("abcd", MaxTextChars/4), MaxTextChars); len(got) != MaxTextChars/2+1 {
		t.Errorf("got %d tokens", len(got))
	}
	if d := time.Since(start); d > 5*time.Second {
		t.Errorf("took %s", d)
	}
}

func TestOtherTokenizersAreRefused(t *testing.T) {
	for name, change := range map[string]map[string]any{
		"wordpiece": {"type": "WordPiece"},
		"unigram":   {"type": "Unigram"},
		"prefix":    {"continuing_subword_prefix": "##"},
		"no bytes":  {"byte_fallback": false},
	} {
		if _, err := testTokenizer(t, func(model map[string]any) { maps.Copy(model, change) }); err == nil {
			t.Errorf("%s: no error", name)
		}
	}
}
