//go:build onnx

// needs the real models and libonnxruntime:
//
//	TEST_MODEL_DIR=/models ONNXRUNTIME_LIB=/usr/lib/libonnxruntime.so go test -tags onnx ./internal/encode
package encode

import (
	"context"
	"encoding/json"
	"errors"
	"math"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
)

var testONNX struct {
	once sync.Once
	enc  *onnx
	err  error
}

func openTestONNX(t *testing.T) *onnx {
	dir := os.Getenv("TEST_MODEL_DIR")
	if dir == "" {
		t.Skip("TEST_MODEL_DIR not set, skipping tests with real models")
	}
	testONNX.once.Do(func() {
		var enc Encoder
		enc, testONNX.err = openONNX(Config{Backend: "onnx", ModelDir: dir, Pooling: "mean", OnnxLib: os.Getenv("ONNXRUNTIME_LIB")})
		if testONNX.err == nil {
			testONNX.enc = enc.(*onnx)
		}
	})
	if testONNX.err != nil {
		t.Fatal(testONNX.err)
	}
	return testONNX.enc
}

func cosine(a, b []float32) float64 {
	var s float64
	for i := range a {
		s += float64(a[i]) * float64(b[i])
	}
	return s
}

// what the original python models say, see testdata/reference.py
type reference struct {
	Texts      []string
	Tokens     [][]int64
	Vectors    [][]float32
	Query      string
	Docs       []string
	PairTokens [][]int64 `json:"pair_tokens"`
	Scores     []float32
}

func readReference(t *testing.T) (ref reference) {
	raw, err := os.ReadFile("testdata/reference.json")
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(raw, &ref); err != nil {
		t.Fatal(err)
	}
	return ref
}

func TestONNXEmbedsLikeTheOriginal(t *testing.T) {
	e, ref := openTestONNX(t), readReference(t)
	tk := e.embed.tk
	for i, text := range ref.Texts {
		if got := tk.frame.single(tk.tokenize(text, onnxMaxSeq)); !slices.Equal(got, ref.Tokens[i]) {
			t.Errorf("%.40q: tokens\n%v, want\n%v", text, got, ref.Tokens[i])
		}
	}
	res, err := e.Embed(context.Background(), ref.Texts)
	if err != nil {
		t.Fatal(err)
	}
	for i, text := range ref.Texts {
		c := cosine(res.Vectors[i], ref.Vectors[i])
		t.Logf("%.40q: cosine %.5f", text, c)
		if c < 0.999 {
			t.Errorf("%.40q: cosine to the original is %.5f", text, c)
		}
	}
}

func TestONNXReranksLikeTheOriginal(t *testing.T) {
	e, ref := openTestONNX(t), readReference(t)
	res, err := e.Rerank(context.Background(), ref.Query, ref.Docs)
	if e.rerank == nil {
		if !errors.Is(err, ErrNotImplemented) {
			t.Errorf("got %v without a rerank model", err)
		}
		t.Skip("no rerank model")
	}
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("scores %v, want %v", res.Scores, ref.Scores)
	tk := e.rerank.tk
	query := tk.tokenize(ref.Query, onnxMaxSeq)
	for i, doc := range ref.Docs {
		if got := tk.frame.pair(query, tk.tokenize(doc, onnxMaxSeq)); !slices.Equal(got, ref.PairTokens[i]) {
			t.Errorf("%.40q: tokens\n%v, want\n%v", doc, got, ref.PairTokens[i])
		}
		if d := math.Abs(float64(res.Scores[i] - ref.Scores[i])); d > 0.15 {
			t.Errorf("%.40q: score %.3f, want %.3f", doc, res.Scores[i], ref.Scores[i])
		}
	}
}

func TestONNXBatchEqualsSingle(t *testing.T) {
	e := openTestONNX(t)
	texts := []string{"short", strings.Repeat("a much longer mail about an invoice ", 200), "", "the meeting is tomorrow at noon", "Grüße aus Köln"}
	batch, err := e.Embed(context.Background(), texts)
	if err != nil {
		t.Fatal(err)
	}
	tokens := 0
	for i, text := range texts {
		one, err := e.Embed(context.Background(), []string{text})
		if err != nil {
			t.Fatal(err)
		}
		tokens += one.Usage.InputTokens
		if c := cosine(batch.Vectors[i], one.Vectors[0]); math.Abs(c-1) > 1e-3 {
			t.Errorf("text %d: cosine between batch and single run is %.5f", i, c)
		}
	}
	if batch.Usage.InputTokens != tokens {
		t.Errorf("batch counted %d tokens, single runs %d", batch.Usage.InputTokens, tokens)
	}
}

func TestONNXPairKeepsBothSides(t *testing.T) {
	tk := openTestONNX(t).embed.tk
	q, d := tk.tokenize(strings.Repeat("invoice ", 400), onnxMaxSeq), tk.tokenize(strings.Repeat("delivery ", 300), onnxMaxSeq)
	r := tk.frame.pair(q, d)
	if len(r) != onnxMaxSeq {
		t.Errorf("pair has %d tokens, want all %d used", len(r), onnxMaxSeq)
	}
	kept := 0
	for _, id := range r {
		if id == d[1] {
			kept++
		}
	}
	if kept < 250 {
		t.Errorf("only %d tokens of the document are left", kept)
	}
}

func TestONNXModelNameFollowsTheFiles(t *testing.T) {
	dir := t.TempDir()
	write := func(name, content string) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
		return path
	}
	write("config.json", `{"_name_or_path": "acme/model"}`)
	model, tokenizer := write("model.onnx", "one"), write("tokenizer.json", "{}")
	names := map[string]bool{}
	for range 2 {
		name, err := modelName(dir, model, tokenizer)
		if err != nil || !strings.HasPrefix(name, "acme/model-") {
			t.Fatalf("got %q, %v", name, err)
		}
		names[name] = true
		write("model.onnx", "two")
	}
	if len(names) != 2 {
		t.Errorf("another file has the same name: %v", names)
	}
}

func TestONNXCancelStopsTheModel(t *testing.T) {
	e := openTestONNX(t)
	texts := slices.Repeat([]string{strings.Repeat("a much longer mail about an invoice ", 200)}, MaxTexts)
	ctx, cancel := context.WithTimeout(context.Background(), 300*time.Millisecond)
	defer cancel()
	start := time.Now()
	_, err := e.Embed(ctx, texts)
	if !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("got %v, want deadline exceeded", err)
	}
	if d := time.Since(start); d > 2*time.Second {
		t.Errorf("came back %s after a 300ms deadline", d)
	}
	if _, err := e.Embed(context.Background(), []string{"still works"}); err != nil {
		t.Errorf("after a cancelled run: %v", err)
	}
}

func TestONNXConcurrent(t *testing.T) {
	e := openTestONNX(t)
	var wg sync.WaitGroup
	for range 4 {
		wg.Go(func() {
			if _, err := e.Embed(context.Background(), []string{"Grüße aus Köln", "hello world"}); err != nil {
				t.Error(err)
			}
			if _, err := e.Rerank(context.Background(), "invoice", []string{"your invoice", "nice weather"}); err != nil && e.rerank != nil {
				t.Error(err)
			}
		})
	}
	wg.Wait()
}
