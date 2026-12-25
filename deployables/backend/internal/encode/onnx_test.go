//go:build onnx

// needs the real models and libonnxruntime:
//
//	TEST_MODEL_DIR=/models ONNXRUNTIME_LIB=/usr/lib/libonnxruntime.so go test -tags onnx ./internal/encode
package encode

import (
	"context"
	"errors"
	"math"
	"os"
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
		enc, testONNX.err = openONNX(Config{Backend: "onnx", ModelDir: dir, Pooling: "cls", OnnxLib: os.Getenv("ONNXRUNTIME_LIB")})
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

func TestONNXUmlautsAreNotUnknown(t *testing.T) {
	e := openTestONNX(t)
	res, err := e.Embed(context.Background(), []string{"Überweisung", "Kündigung", "Uberweisung"})
	if err != nil {
		t.Fatal(err)
	}
	if c := cosine(res.Vectors[0], res.Vectors[1]); c > 0.99 {
		t.Errorf("two different words with umlauts have cosine %.4f", c)
	}
	if c := cosine(res.Vectors[0], res.Vectors[2]); c < 0.999 {
		t.Errorf("an uncased bert drops accents, want the same vector, got cosine %.4f", c)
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
	m := openTestONNX(t).rerank
	q, err := m.tokenize(context.Background(), strings.Repeat("invoice ", 400))
	if err != nil {
		t.Fatal(err)
	}
	d, err := m.tokenize(context.Background(), strings.Repeat("delivery ", 300))
	if err != nil {
		t.Fatal(err)
	}
	r := m.frame.pair(q, d)
	if len(r.ids) != onnxMaxSeq {
		t.Errorf("pair has %d tokens, want all %d used", len(r.ids), onnxMaxSeq)
	}
	if n := len(r.ids) - r.second; n < 250 {
		t.Errorf("only %d tokens of the document are left", n)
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
			if _, err := e.Rerank(context.Background(), "invoice", []string{"your invoice", "nice weather"}); err != nil {
				t.Error(err)
			}
		})
	}
	wg.Wait()
}
