//go:build onnx

// onnx needs cgo and libonnxruntime; the docker image builds with -tags onnx.
// without the tag onnx_disabled.go is compiled instead so stub dev works anywhere.
package encode

import (
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"sync"

	"github.com/sugarme/tokenizer"
	"github.com/sugarme/tokenizer/pretrained"
	ort "github.com/yalue/onnxruntime_go"
)

// layout under MODEL_DIR: embed/ and rerank/, each with tokenizer.json and the graph as
// model.onnx (optimum export) or onnx/model.onnx (huggingface hub layout, eg Xenova/*)
const (
	onnxEmbedDir  = "embed"
	onnxRerankDir = "rerank"
	onnxMaxSeq    = 512

	onnxBatchTokens = 4096 // per model run with padding, 8 full rows
	onnxChunkBytes  = 512  // text handed to the tokenizer at once

	// part of the embed model name: raise it when the same text turns into other tokens, the vectors do
	// not fit to the stored ones then and clients embed again. 2: umlauts and accents are not [UNK] anymore
	onnxTextRev = "-t2"
)

var onnxModelFiles = []string{"model.onnx", filepath.Join("onnx", "model.onnx")}

func findModelFile(dir string) (string, error) {
	for _, name := range onnxModelFiles {
		p := filepath.Join(dir, name)
		if _, err := os.Stat(p); err == nil {
			return p, nil
		}
	}
	return "", fmt.Errorf("no model.onnx or onnx/model.onnx in %s", dir)
}

var ortInit struct {
	once sync.Once
	err  error
}

// the runtime environment is process wide and may only be created once
func initRuntime(lib string) error {
	ortInit.once.Do(func() {
		if lib != "" {
			ort.SetSharedLibraryPath(lib)
		}
		ortInit.err = ort.InitializeEnvironment()
	})
	return ortInit.err
}

// one tokenizer + session pair; inputs are the graph names in graph order
type onnxModel struct {
	name      string
	tk        *tokenizer.Tokenizer
	normalize func(string) string // nil: the tokenizer does it itself
	session   *ort.DynamicAdvancedSession
	inputs    []string
	outDims   ort.Shape
	padID     int64
	frame     frame
	// ort sessions are thread safe, but parallel runs only fight over the same cores.
	// taken per batch, so a small request does not wait for all of a big one
	turn chan struct{}
}

// frame holds the special tokens around the input: [CLS] a [SEP] and [CLS] a [SEP] b [SEP]
type frame struct {
	pre, end           []int64 // single text
	mid, pairEnd       []int64
	firstType, secType int64
}

type onnx struct {
	info    Info
	pooling string
	embed   *onnxModel
	rerank  *onnxModel
}

func openONNX(cfg Config) (Encoder, error) {
	if err := checkModelDir(cfg.ModelDir); err != nil {
		return nil, err
	}
	if cfg.Pooling != "cls" && cfg.Pooling != "mean" {
		return nil, fmt.Errorf("onnx backend: pooling must be cls or mean, got %q", cfg.Pooling)
	}
	if err := initRuntime(cfg.OnnxLib); err != nil {
		return nil, fmt.Errorf("onnx backend: runtime: %w", err)
	}

	opts, err := ort.NewSessionOptions()
	if err != nil {
		return nil, err
	}
	defer func() { _ = opts.Destroy() }()
	_ = opts.SetIntraOpNumThreads(runtime.GOMAXPROCS(0)) // knows the cpu limit of the container, NumCPU does not
	_ = opts.SetGraphOptimizationLevel(ort.GraphOptimizationLevelEnableAll)

	embed, err := openModel(filepath.Join(cfg.ModelDir, onnxEmbedDir), opts)
	if err != nil {
		return nil, fmt.Errorf("onnx backend: embed: %w", err)
	}
	rerank, err := openModel(filepath.Join(cfg.ModelDir, onnxRerankDir), opts)
	if err != nil {
		embed.close()
		return nil, fmt.Errorf("onnx backend: rerank: %w", err)
	}

	e := &onnx{pooling: cfg.Pooling, embed: embed, rerank: rerank}
	dim := 0
	if n := len(embed.outDims); n > 0 && embed.outDims[n-1] > 0 {
		dim = int(embed.outDims[n-1])
	}
	e.info = Info{Backend: "onnx", EmbedModel: embed.name + onnxTextRev, EmbedDim: dim, RerankModel: rerank.name}

	// warm up: the first run pays for lazy allocation and catches a broken export at startup, not on a user
	res, err := e.Embed(context.Background(), []string{"warm up"})
	if err != nil {
		_ = e.Close()
		return nil, fmt.Errorf("onnx backend: warm up: %w", err)
	}
	if e.info.EmbedDim == 0 {
		e.info.EmbedDim = len(res.Vectors[0])
	}
	if _, err := e.Rerank(context.Background(), "warm up", []string{"warm up"}); err != nil {
		_ = e.Close()
		return nil, fmt.Errorf("onnx backend: warm up: %w", err)
	}
	return e, nil
}

func checkModelDir(modelDir string) error {
	for _, sub := range []string{onnxEmbedDir, onnxRerankDir} {
		dir := filepath.Join(modelDir, sub)
		if _, err := findModelFile(dir); err != nil {
			return fmt.Errorf("onnx backend: %w", err)
		}
		if _, err := os.Stat(filepath.Join(dir, "tokenizer.json")); err != nil {
			return fmt.Errorf("onnx backend: missing tokenizer.json in %s", dir)
		}
	}
	return nil
}

func openModel(dir string, opts *ort.SessionOptions) (*onnxModel, error) {
	modelPath, err := findModelFile(dir)
	if err != nil {
		return nil, err
	}
	inputs, outputs, err := ort.GetInputOutputInfo(modelPath)
	if err != nil {
		return nil, err
	}
	if len(outputs) == 0 {
		return nil, errors.New("model has no outputs")
	}
	name, err := modelName(dir, modelPath)
	if err != nil {
		return nil, err
	}
	m := &onnxModel{name: name, outDims: outputs[0].Dimensions, turn: make(chan struct{}, 1)}
	for _, in := range inputs {
		switch in.Name {
		case "input_ids", "attention_mask", "token_type_ids":
			m.inputs = append(m.inputs, in.Name)
		default:
			return nil, fmt.Errorf("unexpected model input %q", in.Name)
		}
	}

	if err := m.loadTokenizer(filepath.Join(dir, "tokenizer.json")); err != nil {
		return nil, fmt.Errorf("tokenizer: %w", err)
	}
	for _, tok := range []string{"[PAD]", "<pad>"} { // bert vs xlm-r; padded positions are masked anyway
		if id, ok := m.tk.TokenToId(tok); ok {
			m.padID = int64(id)
			break
		}
	}

	m.session, err = ort.NewDynamicAdvancedSession(modelPath, m.inputs, []string{outputs[0].Name}, opts)
	if err != nil {
		return nil, err
	}
	return m, nil
}

// modelName reads optimum's config.json if present, else the directory name and a hash of the
// graph. clients store the vectors and tell by the name when they come from another model
func modelName(dir, modelPath string) (string, error) {
	if raw, err := os.ReadFile(filepath.Join(dir, "config.json")); err == nil {
		var cfg struct {
			Name string `json:"_name_or_path"`
		}
		if json.Unmarshal(raw, &cfg) == nil && cfg.Name != "" {
			return cfg.Name, nil
		}
	}
	f, err := os.Open(modelPath)
	if err != nil {
		return "", err
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return "", err
	}
	return fmt.Sprintf("onnx-%s-%x", filepath.Base(dir), h.Sum(nil)[:4]), nil
}

func (m *onnxModel) close() {
	if m.session != nil {
		_ = m.session.Destroy()
	}
}

// --- tokenizing ---

func (m *onnxModel) loadTokenizer(path string) error {
	raw, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	var cfg struct {
		Normalizer struct {
			bertNormalizer
			Sequence []struct {
				Type string `json:"type"`
			} `json:"normalizers"`
		} `json:"normalizer"`
	}
	if err := json.Unmarshal(raw, &cfg); err != nil {
		return err
	}
	if m.tk, err = pretrained.FromFile(path); err != nil {
		return err
	}
	first := cfg.Normalizer.Type
	if seq := cfg.Normalizer.Sequence; len(seq) > 0 {
		first = seq[0].Type
	}
	switch {
	case cfg.Normalizer.Type == "BertNormalizer": // the settings are only read from a plain one
		m.normalize = cfg.Normalizer.normalize
	case first == "Precompiled":
		m.normalize = spmNormalize
	}
	if m.normalize != nil {
		m.tk.WithNormalizer(nil)
	}
	return m.readFrame()
}

// readFrame learns the special tokens from two encoded samples, they differ between bert and xlm-r
func (m *onnxModel) readFrame() error {
	single, err := m.tk.EncodeSingle("a", true)
	if err != nil {
		return err
	}
	pair, err := m.tk.EncodePair("a", "b", true)
	if err != nil {
		return err
	}
	a, err := m.tokenize(context.Background(), "a")
	if err != nil {
		return err
	}
	b, err := m.tokenize(context.Background(), "b")
	if err != nil {
		return err
	}
	if len(a) != 1 || len(b) != 1 {
		return errors.New("cannot read the special tokens, \"a\" and \"b\" are not single tokens")
	}
	s, p := toInt64(single.Ids), toInt64(pair.Ids)
	si, pi, pj := slices.Index(s, a[0]), slices.Index(p, a[0]), slices.Index(p, b[0])
	if si < 0 || pi != si || pj < pi {
		return errors.New("cannot read the special tokens, unexpected template")
	}
	m.frame = frame{
		pre: s[:si], end: s[si+1:],
		mid: p[pi+1 : pj], pairEnd: p[pj+1:],
		firstType: int64(pair.TypeIds[pi]), secType: int64(pair.TypeIds[pj]),
	}
	return nil
}

func toInt64(in []int) []int64 {
	out := make([]int64, len(in))
	for i, v := range in {
		out[i] = int64(v)
	}
	return out
}

// tokenize returns the ids of text without special tokens. the model never sees more than
// onnxMaxSeq tokens and the library gets slower with the square of the input, so it is fed
// in chunks and only as far as needed
func (m *onnxModel) tokenize(ctx context.Context, text string) ([]int64, error) {
	if m.normalize != nil {
		text = m.normalize(text)
	}
	ids := []int64{}
	for text != "" && len(ids) < onnxMaxSeq {
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		var chunk string
		chunk, text = nextChunk(text, onnxChunkBytes)
		enc, err := m.tk.EncodeSingleSequence(tokenizer.NewInputSequence(chunk), 0, tokenizer.Byte)
		if err != nil {
			return nil, err
		}
		ids = append(ids, toInt64(enc.Ids)...)
	}
	return ids[:min(len(ids), onnxMaxSeq)], nil
}

// row is one model input with its special tokens
type row struct {
	ids    []int64
	second int // where the second text starts, len(ids) without one
}

func (f frame) single(a []int64) row {
	a = a[:min(len(a), onnxMaxSeq-len(f.pre)-len(f.end))]
	ids := slices.Concat(f.pre, a, f.end)
	return row{ids: ids, second: len(ids)}
}

func (f frame) pair(a, b []int64) row {
	na, nb := truncatePair(len(a), len(b), onnxMaxSeq-len(f.pre)-len(f.mid)-len(f.pairEnd))
	return row{
		ids:    slices.Concat(f.pre, a[:na], f.mid, b[:nb], f.pairEnd),
		second: len(f.pre) + na + len(f.mid),
	}
}

// --- batching ---

type batch struct {
	ids, mask, types []int64 // flat, row major, padded to seq
	rows, seq        int
	tokens           int // sum of mask
}

func (m *onnxModel) buildBatch(rows []row, pick []int) batch {
	b := batch{rows: len(pick)}
	for _, r := range pick {
		b.seq = max(b.seq, len(rows[r].ids))
	}
	n := b.rows * b.seq
	b.ids, b.mask, b.types = make([]int64, n), make([]int64, n), make([]int64, n)
	for i, r := range pick {
		off := i * b.seq
		for t, id := range rows[r].ids {
			b.ids[off+t], b.mask[off+t], b.types[off+t] = id, 1, m.frame.firstType
			if t >= rows[r].second {
				b.types[off+t] = m.frame.secType
			}
		}
		for t := len(rows[r].ids); t < b.seq; t++ {
			b.ids[off+t] = m.padID
		}
		b.tokens += len(rows[r].ids)
	}
	return b
}

// forEachBatch runs all rows in small batches and hands out every output tensor with the rows in it.
// returns the tokens processed so far, also on error
func (m *onnxModel) forEachBatch(ctx context.Context, rows []row, fn func(pick []int, b batch, out *ort.Tensor[float32]) error) (int, error) {
	lens := make([]int, len(rows))
	for i, r := range rows {
		lens[i] = len(r.ids)
	}
	tokens := 0
	for _, pick := range planBatches(lens, onnxBatchTokens) {
		b := m.buildBatch(rows, pick)
		out, err := m.run(ctx, b)
		if err != nil {
			return tokens, err
		}
		tokens += b.tokens
		err = fn(pick, b, out)
		_ = out.Destroy()
		if err != nil {
			return tokens, err
		}
	}
	return tokens, nil
}

// run returns the output tensor, which the caller must Destroy. a cancelled ctx stops the model
func (m *onnxModel) run(ctx context.Context, b batch) (*ort.Tensor[float32], error) {
	select {
	case m.turn <- struct{}{}:
		defer func() { <-m.turn }()
	case <-ctx.Done():
		return nil, ctx.Err()
	}

	shape := ort.NewShape(int64(b.rows), int64(b.seq))
	values := make([]ort.Value, 0, len(m.inputs))
	defer func() {
		for _, v := range values {
			_ = v.Destroy()
		}
	}()
	for _, name := range m.inputs {
		var data []int64
		switch name {
		case "input_ids":
			data = b.ids
		case "attention_mask":
			data = b.mask
		case "token_type_ids":
			data = b.types
		}
		t, err := ort.NewTensor(shape, data)
		if err != nil {
			return nil, err
		}
		values = append(values, t)
	}

	opts, err := ort.NewRunOptions()
	if err != nil {
		return nil, err
	}
	stopped := make(chan struct{})
	stop := context.AfterFunc(ctx, func() {
		_ = opts.Terminate()
		close(stopped)
	})
	outputs := []ort.Value{nil} // nil: ort allocates, we own it
	err = m.session.RunWithOptions(values, outputs, opts)
	if !stop() {
		<-stopped // still using opts
	}
	_ = opts.Destroy()
	if err != nil {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		return nil, err
	}
	out, ok := outputs[0].(*ort.Tensor[float32])
	if !ok {
		_ = outputs[0].Destroy()
		return nil, fmt.Errorf("unexpected output type %T", outputs[0])
	}
	return out, nil
}

// --- Encoder ---

func (e *onnx) Embed(ctx context.Context, texts []string) (EmbedResult, error) {
	rows := make([]row, len(texts))
	for i, t := range texts {
		ids, err := e.embed.tokenize(ctx, t)
		if err != nil {
			return EmbedResult{}, err
		}
		rows[i] = e.embed.frame.single(ids)
	}

	res := EmbedResult{Vectors: make([][]float32, len(rows))}
	var err error
	res.Usage.InputTokens, err = e.embed.forEachBatch(ctx, rows, func(pick []int, b batch, out *ort.Tensor[float32]) error {
		shape := out.GetShape() // [rows, seq, dim]
		if len(shape) != 3 {
			return fmt.Errorf("embed output has shape %v, want [batch, seq, dim]", shape)
		}
		dim := int(shape[2])
		data := out.GetData()
		for i, r := range pick {
			v := make([]float32, dim)
			hidden := data[i*b.seq*dim : (i+1)*b.seq*dim]
			if e.pooling == "cls" {
				copy(v, hidden[:dim]) // token 0
			} else {
				meanPool(v, hidden, b.mask[i*b.seq:(i+1)*b.seq], dim)
			}
			l2normalize(v)
			res.Vectors[r] = v
		}
		return nil
	})
	return res, err
}

func (e *onnx) Rerank(ctx context.Context, query string, docs []string) (RerankResult, error) {
	q, err := e.rerank.tokenize(ctx, query)
	if err != nil {
		return RerankResult{}, err
	}
	rows := make([]row, len(docs))
	for i, d := range docs {
		ids, err := e.rerank.tokenize(ctx, d)
		if err != nil {
			return RerankResult{}, err
		}
		rows[i] = e.rerank.frame.pair(q, ids)
	}

	res := RerankResult{Scores: make([]float32, len(rows))}
	res.Usage.InputTokens, err = e.rerank.forEachBatch(ctx, rows, func(pick []int, b batch, out *ort.Tensor[float32]) error {
		data := out.GetData() // [rows, 1] or [rows]
		if len(data) < b.rows {
			return fmt.Errorf("rerank output has %d values for %d docs", len(data), b.rows)
		}
		stride := len(data) / b.rows
		for i, r := range pick {
			res.Scores[r] = data[i*stride] // raw logit; order is what matters, sigmoid is the clients call
		}
		return nil
	})
	return res, err
}

func (e *onnx) Info() Info { return e.info }

func (e *onnx) Close() error {
	e.embed.close()
	e.rerank.close()
	return ort.DestroyEnvironment()
}

// --- maths ---

// meanPool averages the token vectors where mask == 1; accumulates in float64
func meanPool(dst []float32, row []float32, mask []int64, dim int) {
	acc := make([]float64, dim)
	var n float64
	for t, m := range mask {
		if m == 0 {
			continue
		}
		n++
		tok := row[t*dim : (t+1)*dim]
		for i, x := range tok {
			acc[i] += float64(x)
		}
	}
	if n == 0 {
		return
	}
	for i := range dst {
		dst[i] = float32(acc[i] / n)
	}
}

func l2normalize(v []float32) {
	var s float64
	for _, x := range v {
		s += float64(x) * float64(x)
	}
	if s == 0 {
		return
	}
	f := float32(1 / math.Sqrt(s))
	for i := range v {
		v[i] *= f
	}
}
