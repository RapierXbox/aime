package encode

import (
	"container/heap"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"slices"
	"strings"
	"unicode"
	"unicode/utf8"
)

// stands for a space, every word starts with it
const metaspace = "▁"

// tokenizer reads the tokenizer.json of the gemma and mmBERT family: bpe inside of words, characters
// without a token as bytes. the go library we had drops the line breaks of these
type tokenizer struct {
	vocab  map[string]int32
	merges map[[2]int32]merge
	added  map[byte][]addedToken // by first byte, longest first
	bytes  [256]int32            // tokens for single bytes, -1 without one
	unk    int32
	pad    int64
	frame  frame
}

type merge struct{ rank, id int32 }

type addedToken struct {
	ID         int32  `json:"id"`
	Content    string `json:"content"`
	Normalized bool   `json:"normalized"`
	LStrip     bool   `json:"lstrip"` // takes the spaces in front with it
	RStrip     bool   `json:"rstrip"`
	SingleWord bool   `json:"single_word"`
}

// frame holds the special tokens around the input: <bos> a <eos> and <bos> a <eos> b <eos>
type frame struct {
	pre, end     []int64 // single text
	mid, pairEnd []int64
}

type tokenizerFile struct {
	AddedTokens   json.RawMessage `json:"added_tokens"`
	Normalizer    json.RawMessage `json:"normalizer"`
	PreTokenizer  json.RawMessage `json:"pre_tokenizer"`
	PostProcessor json.RawMessage `json:"post_processor"`
	Model         json.RawMessage `json:"model"`
}

// tokenizers of different models are often the same, and one takes some 50 MB
type tokenizerCache map[[sha256.Size]byte]*tokenizer

func (c tokenizerCache) load(path string) (*tokenizer, error) {
	raw, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var f tokenizerFile
	if err := json.Unmarshal(raw, &f); err != nil {
		return nil, err
	}
	// the rest is padding and truncation, that is done here
	key := sha256.Sum256(slices.Concat(f.AddedTokens, f.Normalizer, f.PreTokenizer, f.PostProcessor, f.Model))
	if tk, ok := c[key]; ok {
		return tk, nil
	}
	tk, err := newTokenizer(f)
	if err != nil {
		return nil, err
	}
	c[key] = tk
	return tk, nil
}

func newTokenizer(f tokenizerFile) (*tokenizer, error) {
	var norm struct {
		Type    string
		Pattern struct{ String string }
		Content string
	}
	var pre struct {
		Type          string
		Replacement   string
		PrependScheme string `json:"prepend_scheme"`
		Split         bool
	}
	var model struct {
		Type         string
		UnkToken     string  `json:"unk_token"`
		Prefix       *string `json:"continuing_subword_prefix"`
		Suffix       *string `json:"end_of_word_suffix"`
		FuseUnk      bool    `json:"fuse_unk"`
		ByteFallback bool    `json:"byte_fallback"`
		IgnoreMerges bool    `json:"ignore_merges"`
		Vocab        map[string]int32
		Merges       [][2]string
	}
	var added []addedToken
	if err := errors.Join(json.Unmarshal(f.Normalizer, &norm), json.Unmarshal(f.PreTokenizer, &pre),
		json.Unmarshal(f.Model, &model), json.Unmarshal(f.AddedTokens, &added)); err != nil {
		return nil, err
	}
	// anything else would give wrong tokens without an error
	if norm.Type != "Replace" || norm.Pattern.String != " " || norm.Content != metaspace ||
		pre.Type != "Metaspace" || pre.Replacement != metaspace || pre.PrependScheme != "always" || !pre.Split ||
		model.Type != "BPE" || !model.FuseUnk || !model.ByteFallback || model.IgnoreMerges || model.Prefix != nil || model.Suffix != nil {
		return nil, errors.New("not a tokenizer of the gemma family, only these are supported")
	}

	t := &tokenizer{vocab: model.Vocab, merges: make(map[[2]int32]merge, len(model.Merges)), added: map[byte][]addedToken{}}
	var ok bool
	if t.unk, ok = t.vocab[model.UnkToken]; !ok {
		return nil, fmt.Errorf("unknown token %q is not in the vocabulary", model.UnkToken)
	}
	for b := range t.bytes {
		if t.bytes[b], ok = t.vocab[fmt.Sprintf("<0x%02X>", b)]; !ok {
			t.bytes[b] = -1
		}
	}
	for rank, m := range model.Merges {
		a, okA := t.vocab[m[0]]
		b, okB := t.vocab[m[1]]
		id, okID := t.vocab[m[0]+m[1]]
		if !okA || !okB || !okID {
			return nil, fmt.Errorf("merge %q is not in the vocabulary", m)
		}
		t.merges[[2]int32{a, b}] = merge{rank: int32(rank), id: id}
	}
	for _, a := range added {
		if a.Content == "" || a.Normalized || a.RStrip || a.SingleWord {
			return nil, fmt.Errorf("added token %q has options that are not supported", a.Content)
		}
		if a.Content == "<pad>" {
			t.pad = int64(a.ID)
		}
		t.added[a.Content[0]] = append(t.added[a.Content[0]], a)
	}
	for _, list := range t.added {
		slices.SortFunc(list, func(a, b addedToken) int { return len(b.Content) - len(a.Content) })
	}
	var err error
	t.frame, err = readFrame(f.PostProcessor)
	return t, err
}

// readFrame takes the special tokens from the templates of the post processor
func readFrame(raw json.RawMessage) (frame, error) {
	type piece struct {
		SpecialToken *struct{ ID string }
		Sequence     *struct{ ID string }
	}
	var post struct {
		Type          string
		Single, Pair  []piece
		SpecialTokens map[string]struct{ IDs []int64 } `json:"special_tokens"`
	}
	if err := json.Unmarshal(raw, &post); err != nil {
		return frame{}, err
	}
	// the special tokens before, between and after the texts
	split := func(pieces []piece) [][]int64 {
		out := [][]int64{{}}
		for _, p := range pieces {
			if p.Sequence != nil {
				out = append(out, []int64{})
			} else if p.SpecialToken != nil {
				out[len(out)-1] = append(out[len(out)-1], post.SpecialTokens[p.SpecialToken.ID].IDs...)
			}
		}
		return out
	}
	single, pair := split(post.Single), split(post.Pair)
	if post.Type != "TemplateProcessing" || len(single) != 2 || len(pair) != 3 || !slices.Equal(single[0], pair[0]) {
		return frame{}, errors.New("unexpected template for the special tokens")
	}
	return frame{pre: single[0], end: single[1], mid: pair[1], pairEnd: pair[2]}, nil
}

// tokenize returns the ids of text without the special tokens around it, at most limit
func (t *tokenizer) tokenize(text string, limit int) []int64 {
	ids := []int64{}
	start := 0 // of the text since the last added token
	for i := 0; i < len(text) && len(ids) < limit; {
		tok, ok := t.addedAt(text[i:])
		if !ok {
			i++
			continue
		}
		before := text[start:i]
		if tok.LStrip {
			before = strings.TrimRightFunc(before, unicode.IsSpace)
		}
		ids = append(t.words(ids, before, limit), int64(tok.ID))
		i += len(tok.Content)
		start = i
	}
	ids = t.words(ids, text[start:], limit)
	return ids[:min(len(ids), limit)]
}

func (t *tokenizer) addedAt(text string) (addedToken, bool) {
	for _, a := range t.added[text[0]] {
		if strings.HasPrefix(text, a.Content) {
			return a, true
		}
	}
	return addedToken{}, false
}

func (t *tokenizer) words(ids []int64, text string, limit int) []int64 {
	if text == "" {
		return ids
	}
	text = strings.ReplaceAll(text, " ", metaspace)
	if !strings.HasPrefix(text, metaspace) {
		text = metaspace + text
	}
	for text != "" && len(ids) < limit {
		word := text
		if next := strings.Index(text[len(metaspace):], metaspace); next >= 0 {
			word = text[:len(metaspace)+next]
		}
		text = text[len(word):]
		ids = t.bpe(ids, word)
	}
	return ids
}

// symbol is a token of the word while it is merged, a list so that a long word stays fast
type symbol struct {
	id         int32
	prev, next int // -1 at the ends
	gone       bool
}

func (t *tokenizer) bpe(ids []int64, word string) []int64 {
	syms := t.symbols(word)
	var queue mergeQueue
	push := func(left int) {
		if left < 0 || syms[left].next < 0 {
			return
		}
		if m, ok := t.merges[[2]int32{syms[left].id, syms[syms[left].next].id}]; ok {
			queue = append(queue, candidate{merge: m, left: left})
		}
	}
	for i := range syms {
		push(i)
	}
	heap.Init(&queue)
	for len(queue) > 0 {
		c := heap.Pop(&queue).(candidate)
		left := &syms[c.left]
		if left.gone || left.next < 0 {
			continue
		}
		// one of the two was merged with another one in the meantime
		if m, ok := t.merges[[2]int32{left.id, syms[left.next].id}]; !ok || m.id != c.id {
			continue
		}
		right := &syms[left.next]
		right.gone = true
		left.id, left.next = c.id, right.next
		if left.next >= 0 {
			syms[left.next].prev = c.left
		}
		for _, i := range []int{left.prev, c.left} {
			n := len(queue)
			if push(i); len(queue) > n {
				heap.Fix(&queue, n)
			}
		}
	}
	for _, s := range syms {
		if !s.gone {
			ids = append(ids, int64(s.id))
		}
	}
	return ids
}

// symbols are the characters of word, as bytes if there is no token for one
func (t *tokenizer) symbols(word string) []symbol {
	var ids []int32
	unk := false // several unknown ones in a row become one
	for i := 0; i < len(word); {
		_, size := utf8.DecodeRuneInString(word[i:])
		char := word[i : i+size]
		i += size
		if id, ok := t.vocab[char]; ok {
			ids, unk = append(ids, id), false
			continue
		}
		n := len(ids)
		for _, b := range []byte(char) {
			if t.bytes[b] < 0 {
				ids = ids[:n]
				break
			}
			ids = append(ids, t.bytes[b])
		}
		if len(ids) > n {
			unk = false
		} else if !unk {
			ids, unk = append(ids, t.unk), true
		}
	}
	syms := make([]symbol, len(ids))
	for i, id := range ids {
		syms[i] = symbol{id: id, prev: i - 1, next: i + 1}
	}
	if len(syms) > 0 {
		syms[len(syms)-1].next = -1
	}
	return syms
}

type candidate struct {
	merge
	left int
}

// mergeQueue has the merge with the lowest rank first, the leftmost one on a tie
type mergeQueue []candidate

func (q mergeQueue) Len() int { return len(q) }
func (q mergeQueue) Less(a, b int) bool {
	return q[a].rank < q[b].rank || q[a].rank == q[b].rank && q[a].left < q[b].left
}
func (q mergeQueue) Swap(a, b int) { q[a], q[b] = q[b], q[a] }
func (q *mergeQueue) Push(x any)   { *q = append(*q, x.(candidate)) }
func (q *mergeQueue) Pop() any {
	last := (*q)[len(*q)-1]
	*q = (*q)[:len(*q)-1]
	return last
}
