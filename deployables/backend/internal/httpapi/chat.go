package httpapi

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/rapierxbox/aime/backend/internal/billing"
	"github.com/rapierxbox/aime/backend/internal/llm"
	"github.com/rapierxbox/aime/backend/internal/store"
)

const (
	kindLLM = "llm" // in usage_events and the billing metrics

	// a hold must outlive its call and the booking after it, or the janitor would book it a second time
	holdMargin = 5 * time.Minute

	settleTimeout = 30 * time.Second // giving up means the whole hold is booked, so wait for a slow database

	chatWriteTimeout = 30 * time.Second // for one piece, a client that takes longer is gone
)

// holdTimeout is for the two writes before a call. a variable for the tests
var holdTimeout = chargeTimeout

// chatHeartbeat keeps every proxy on the way from giving up while the model thinks. a variable for the tests
var chatHeartbeat = 15 * time.Second

type chatMessage struct {
	Role    string      `json:"role"` // user | assistant
	Content chatContent `json:"content"`
}

type chatReq struct {
	Model     string        `json:"model"` // a name from GET /v1/models
	System    string        `json:"system"`
	Tools     []chatTool    `json:"tools"` // the client runs them, we only pass the calls on
	Messages  []chatMessage `json:"messages"`
	MaxTokens int64         `json:"max_tokens"` // left out = the most the model may write
	Stream    bool          `json:"stream"`
}

type chatUsage struct {
	InputTokens         int64 `json:"input_tokens"` // without the cached ones
	OutputTokens        int64 `json:"output_tokens"`
	CacheReadTokens     int64 `json:"cache_read_tokens"`
	CacheWriteTokens    int64 `json:"cache_write_tokens"`
	CostMicrocredits    int64 `json:"cost_microcredits"`
	BalanceMicrocredits int64 `json:"balance_microcredits"`
}

// chatRes is the plain answer. the done event of a stream is the same without the message
type chatRes struct {
	Model      string       `json:"model"`
	Message    *chatMessage `json:"message,omitempty"`
	StopReason llm.Stop     `json:"stop_reason"` // end | tool_use | max_tokens | context_full | refusal | other
	Usage      chatUsage    `json:"usage"`
}

type chatErrorRes struct {
	Error string     `json:"error"`
	Usage *chatUsage `json:"usage,omitempty"` // only if the part that came before the error costs something
}

type modelPrice struct {
	Input      int64 `json:"input"`
	Output     int64 `json:"output"`
	CacheRead  int64 `json:"cache_read"`
	CacheWrite int64 `json:"cache_write"`
}

type modelRes struct {
	Model         string     `json:"model"`
	External      bool       `json:"external"` // the text goes to somebody else, ask before the first call
	ContextTokens int64      `json:"context_tokens"`
	MaxTokens     int64      `json:"max_tokens"`
	Tools         bool       `json:"tools"`
	Price         modelPrice `json:"microcredits_per_million_tokens"`
}

// GET /v1/models
func (s *Server) handleListModels(w http.ResponseWriter, r *http.Request) {
	if s.llm == nil {
		s.writeError(w, http.StatusNotImplemented, "backend not available")
		return
	}
	models := []modelRes{}
	for _, m := range s.llm.Models() {
		models = append(models, modelRes{
			Model:         m.Name,
			External:      m.External,
			ContextTokens: m.ContextTokens,
			MaxTokens:     m.MaxTokens,
			Tools:         !m.NoTools,
			Price:         modelPrice{Input: m.InputPrice, Output: m.OutputPrice, CacheRead: m.CacheReadPrice, CacheWrite: m.CacheWritePrice},
		})
	}
	s.writeJSON(w, http.StatusOK, map[string]any{"models": models, "max_body_bytes": s.Cfg.LLM.MaxBodyKB << 10})
}

// POST /v1/chat: limits -> credits on hold -> the call -> what it really cost is booked
func (s *Server) handleChat(w http.ResponseWriter, r *http.Request) {
	accountID, ok := AccountFromContext(r.Context())
	if !ok {
		s.writeUnauthorized(w)
		return
	}
	if s.llm == nil {
		s.writeError(w, http.StatusNotImplemented, "backend not available")
		return
	}
	if !s.limitChat.allow(strconv.FormatInt(accountID, 10), time.Now()) {
		s.Metrics.IncRateLimited(routeLabel(r))
		retryAfter(w, time.Minute/time.Duration(s.Cfg.LLM.AccountPerMinute))
		s.writeError(w, http.StatusTooManyRequests, "too many requests")
		return
	}
	maxBody := s.Cfg.LLM.MaxBodyKB << 10
	if r.ContentLength > maxBody {
		s.writeError(w, http.StatusRequestEntityTooLarge, fmt.Sprintf("the request is larger than %d bytes", maxBody))
		return
	}
	var body chatReq
	if err := s.decodeJSONLimit(w, r, &body, maxBody); err != nil {
		return
	}
	model, ok := s.llm.Model(body.Model)
	if !ok {
		s.writeError(w, http.StatusBadRequest, "unknown model")
		return
	}
	req, problem := body.toLLM(model)
	if problem != "" {
		s.writeError(w, http.StatusBadRequest, problem)
		return
	}
	release, status := s.acquireChat(accountID)
	if release == nil {
		retryAfter(w, 5*time.Second)
		if status == http.StatusTooManyRequests {
			s.writeError(w, status, "too many calls at once")
		} else {
			s.writeError(w, status, "the server is busy, try again later")
		}
		return
	}
	defer release()

	// from here on it does not matter if the client is still there. the answer is read to its end even if
	// nobody listens: only the end has the real usage. a call that is cut off would have to be booked by a
	// guess, and since nobody sees how much the model was thinking, a guess that is never too low is nearly
	// always more than the rest of the answer. hanging up again and again costs the same credits as
	// listening, and the call keeps its place among the calls at once
	ctx := context.WithoutCancel(r.Context())

	worst := model.WorstCost(req)
	hold, err := s.openHold(ctx, accountID, model, worst)
	if err != nil {
		if hold != 0 { // the commit may have gone through without us hearing of it
			s.releaseHold(ctx, accountID, hold)
		}
		s.writeHoldError(w, err)
		return
	}
	if r.Context().Err() != nil { // hung up before anything was sent
		s.releaseHold(ctx, accountID, hold)
		w.WriteHeader(statusClientGone)
		return
	}

	req.Profile = s.chatProfile(ctx, accountID, model)

	// from here on a hold that gets lost is booked in full
	if err := s.markSent(ctx, accountID, hold); err != nil {
		s.releaseHold(ctx, accountID, hold)
		s.writeHoldError(w, err)
		return
	}

	answer := &chatWriter{w: w, rc: http.NewResponseController(w), stream: body.Stream, blocks: body.usesBlocks(),
		until: time.Now().Add(s.Cfg.LLM.Timeout + chatWriteTimeout)}
	res, err := s.runChat(ctx, model, req, answer)
	if err != nil {
		level := s.Log.Warn
		if errors.Is(err, llm.ErrUnavailable) {
			level = s.Log.Error // stays like this until the operator does something
		}
		level("chat call failed", "error", err, "model", model.Name, "backend", model.Backend, "started", res.Started, "profile", req.Profile != "")
	}
	if err != nil && !res.Started {
		s.releaseHold(ctx, accountID, hold)
		s.failChat(answer, s.profileProblem(ctx, accountID, model, req.Profile, err), nil)
		return
	}
	usage := s.settleHold(ctx, accountID, hold, worst, model, req, res)
	if err != nil {
		s.failChat(answer, err, &usage)
		return
	}
	answer.done(chatRes{Model: model.Name, StopReason: res.Stop, Usage: usage})
}

func (s *Server) runChat(ctx context.Context, m *llm.Model, req llm.Request, answer *chatWriter) (llm.Result, error) {
	ctx, cancel := context.WithTimeout(ctx, s.Cfg.LLM.Timeout)
	defer cancel()
	defer answer.heartbeat(chatHeartbeat)()
	s.Metrics.LLMInflight(1)
	defer s.Metrics.LLMInflight(-1)
	start := time.Now()
	res, err := m.Chat(ctx, req, answer.piece)
	s.Metrics.ObserveLLM(m.Name, chatOutcome(err), time.Since(start))
	return res, err
}

// toLLM checks everything that every backend would trip over
func (b chatReq) toLLM(m *llm.Model) (llm.Request, string) {
	req := llm.Request{System: b.System, MaxTokens: b.MaxTokens}
	if b.MaxTokens == 0 {
		req.MaxTokens = m.MaxTokens
	}
	if req.MaxTokens < 1 || req.MaxTokens > m.MaxTokens {
		return req, fmt.Sprintf("max_tokens must be 1..%d", m.MaxTokens)
	}
	var problem string
	if req.Tools, problem = toolsToLLM(b.Tools, m); problem != "" {
		return req, problem
	}
	var waiting map[string]bool // the calls of the message before
	for i, msg := range b.Messages {
		role := llm.RoleUser
		if i%2 == 1 {
			role = llm.RoleAssistant
		}
		if msg.Role != role {
			return req, "user and assistant must take turns, starting with user"
		}
		out, problem := msg.toLLM()
		if problem != "" {
			return req, problem
		}
		if waiting, problem = answerCalls(waiting, out.Blocks); problem != "" {
			return req, problem
		}
		req.Messages = append(req.Messages, out)
	}
	if len(b.Messages)%2 == 0 {
		return req, "the last message must be from user"
	}
	return req, ""
}

// acquireChat never waits: every one of these calls can take minutes. release is nil if there is no place
func (s *Server) acquireChat(accountID int64) (release func(), status int) {
	s.chatMu.Lock()
	defer s.chatMu.Unlock()
	if s.chatting[accountID] >= s.Cfg.LLM.AccountConcurrency {
		return nil, http.StatusTooManyRequests
	}
	select {
	case s.chatSem <- struct{}{}:
	default:
		return nil, http.StatusServiceUnavailable
	}
	s.chatting[accountID]++
	return func() {
		s.chatMu.Lock()
		defer s.chatMu.Unlock()
		if s.chatting[accountID]--; s.chatting[accountID] == 0 {
			delete(s.chatting, accountID)
		}
		<-s.chatSem
	}, 0
}

// --- credits ---

func (s *Server) openHold(ctx context.Context, accountID int64, m *llm.Model, cost int64) (int64, error) {
	ctx, cancel := context.WithTimeout(ctx, holdTimeout)
	defer cancel()
	cfg := s.Cfg.LLM
	return s.Store.OpenHold(ctx, accountID,
		store.NewHold{Model: m.Name, Backend: m.Backend + "/" + m.ID, CostMicrocredits: cost, Lifetime: cfg.Timeout + holdMargin},
		store.LLMCaps{
			AccountDay: cfg.AccountDayCredits * billing.Credit,
			Day:        cfg.DayCredits * billing.Credit,
			Month:      cfg.MonthCredits * billing.Credit,
		})
}

func (s *Server) markSent(ctx context.Context, accountID, hold int64) error {
	ctx, cancel := context.WithTimeout(ctx, holdTimeout)
	defer cancel()
	return s.Store.MarkHoldSent(ctx, accountID, hold)
}

func (s *Server) writeHoldError(w http.ResponseWriter, err error) {
	now := time.Now().UTC()
	tomorrow := time.Date(now.Year(), now.Month(), now.Day()+1, 0, 0, 0, 0, time.UTC)
	nextMonth := time.Date(now.Year(), now.Month()+1, 1, 0, 0, 0, 0, time.UTC)
	switch {
	case errors.Is(err, store.ErrNoCredits):
		s.Metrics.IncRejected(kindLLM)
		s.writeError(w, http.StatusPaymentRequired, "insufficient credits")
	case errors.Is(err, store.ErrAccountCap):
		retryAfter(w, tomorrow.Sub(now))
		s.writeError(w, http.StatusTooManyRequests, "this account reached its limit for today")
	case errors.Is(err, store.ErrDayCap):
		s.Log.Error("chat call refused, LLM_DAY_CREDITS is used up")
		retryAfter(w, tomorrow.Sub(now))
		s.writeError(w, http.StatusServiceUnavailable, "the server reached its limit for today")
	case errors.Is(err, store.ErrMonthCap):
		s.Log.Error("chat call refused, LLM_MONTH_CREDITS is used up")
		retryAfter(w, nextMonth.Sub(now))
		s.writeError(w, http.StatusServiceUnavailable, "the server reached its limit for this month")
	case errors.Is(err, store.ErrNotFound): // account deleted under a live session
		s.writeUnauthorized(w)
	default:
		s.Log.Error("failed to put credits on hold", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
	}
}

// settleHold books what the call cost. if that fails the hold stays and the janitor books all of it later
func (s *Server) settleHold(ctx context.Context, accountID, hold, worst int64, m *llm.Model, req llm.Request, res llm.Result) chatUsage {
	usage, cost := m.Cost(req, res)
	if cost > worst {
		s.Log.Error("a chat call cost more than its hold, only the hold is booked", "model", m.Name, "cost", cost, "hold", worst)
		cost = worst
	}
	s.Metrics.AddLLMTokens(m.Name, usage.Input, usage.Output, usage.CacheRead, usage.CacheWrite)

	ctx, cancel := context.WithTimeout(ctx, settleTimeout)
	defer cancel()
	balance, err := s.Store.SettleHold(ctx, accountID, hold, cost, usage.Total())
	if err != nil {
		s.Metrics.IncChargeFailure(kindLLM)
		s.Log.Error("failed to settle a chat call", "error", err, "account_id", accountID, "hold", hold, "cost", cost)
	} else {
		s.Metrics.AddCharged(kindLLM, cost)
	}
	return chatUsage{
		InputTokens:         usage.Input,
		OutputTokens:        usage.Output,
		CacheReadTokens:     usage.CacheRead,
		CacheWriteTokens:    usage.CacheWrite,
		CostMicrocredits:    cost,
		BalanceMicrocredits: balance,
	}
}

func (s *Server) releaseHold(ctx context.Context, accountID, hold int64) {
	ctx, cancel := context.WithTimeout(ctx, settleTimeout)
	defer cancel()
	// not found: it never got into the database, or the account is gone
	if err := s.Store.ReleaseHold(ctx, accountID, hold); err != nil && !errors.Is(err, store.ErrNotFound) {
		s.Metrics.IncChargeFailure(kindLLM)
		s.Log.Error("failed to release a chat call", "error", err, "account_id", accountID, "hold", hold)
	}
}

// --- answer ---

func chatOutcome(err error) string {
	switch {
	case err == nil:
		return "ok"
	case errors.Is(err, llm.ErrBusy):
		return "busy"
	case errors.Is(err, llm.ErrRejected):
		return "rejected"
	case errors.Is(err, llm.ErrUnavailable):
		return "unavailable"
	case errors.Is(err, llm.ErrTimeout):
		return "timeout"
	default:
		return "failed"
	}
}

// failChat has our own words for every problem, the ones of the backend are not passed on
func (s *Server) failChat(answer *chatWriter, err error, usage *chatUsage) {
	res := chatErrorRes{Usage: usage}
	var status int
	switch {
	case errors.Is(err, llm.ErrBusy):
		status, res.Error = http.StatusServiceUnavailable, "the model is busy, try again later"
		wait := 10 * time.Second
		var e *llm.Error
		if errors.As(err, &e) && e.RetryAfter > 0 {
			wait = e.RetryAfter
		}
		retryAfter(answer.w, wait)
	case errors.Is(err, llm.ErrProfileLimited):
		status, res.Error = http.StatusForbidden, "the model provider limits this account"
	case errors.Is(err, llm.ErrProfileGone):
		status, res.Error = http.StatusBadGateway, "the model is not available for this account"
	case errors.Is(err, llm.ErrRejected):
		status, res.Error = http.StatusBadRequest, "the model did not accept the request, it may be too long"
	case errors.Is(err, llm.ErrUnavailable):
		status, res.Error = http.StatusBadGateway, "the model is not available"
	case errors.Is(err, llm.ErrTimeout):
		status, res.Error = http.StatusGatewayTimeout, "the model took too long"
	default:
		status, res.Error = http.StatusBadGateway, "the model failed"
	}
	answer.fail(status, res)
}

func retryAfter(w http.ResponseWriter, d time.Duration) {
	w.Header().Set("Retry-After", strconv.Itoa(max(1, int(d.Seconds()+0.999))))
}

// chatWriter sends the answer, as server sent events (text, thinking, tool_start and block, then done or error)
// or as one json at the end.
// the status line waits for the first event or heartbeat, so a call the backend turns down right away still
// gets a real status. after a failed write everything is dropped, the client is gone
type chatWriter struct {
	w      http.ResponseWriter
	rc     *http.ResponseController
	stream bool
	blocks bool // the client knows more than text, see usesBlocks
	// only without stream: the blocks that are complete, and the text after them
	content []llm.Block
	text    strings.Builder
	// no write goes past it. a client that reads very slowly would hold the call, and its place among the
	// calls at once, far longer than the timeout and the hold last
	until time.Time

	mu   sync.Mutex // the heartbeat writes from its own goroutine
	open bool
	gone bool
}

func (c *chatWriter) piece(p llm.Piece) {
	switch {
	case p.Text == "" && !c.blocks:
	case !c.stream:
		c.collect(p)
	case p.Text != "":
		c.event("text", map[string]string{"text": p.Text})
	case p.Thinking != "":
		c.event("thinking", map[string]string{"text": p.Thinking})
	case p.Start != nil:
		c.event("tool_start", map[string]string{"id": p.Start.ID, "name": p.Start.Name})
	case p.Block != nil:
		c.event("block", blockJSON(*p.Block))
	}
}

func (c *chatWriter) collect(p llm.Piece) {
	c.text.WriteString(p.Text)
	if p.Block != nil {
		c.endText()
		c.content = append(c.content, *p.Block)
	}
}

func (c *chatWriter) endText() {
	if c.text.Len() > 0 {
		c.content = append(c.content, llm.Block{Type: llm.BlockText, Text: c.text.String()})
		c.text.Reset()
	}
}

func (c *chatWriter) done(res chatRes) {
	if c.stream {
		c.event("done", res)
		return
	}
	res.Message = &chatMessage{Role: llm.RoleAssistant}
	if len(c.content) == 0 {
		res.Message.Content.text = c.text.String()
	} else {
		c.endText()
		res.Message.Content.blocks = c.content
	}
	c.json(http.StatusOK, res)
}

func (c *chatWriter) fail(status int, res chatErrorRes) {
	if c.stream && c.open {
		c.event("error", res)
		return
	}
	c.json(status, res)
}

func (c *chatWriter) json(status int, v any) {
	c.extend()
	c.w.Header().Set("Content-Type", "application/json")
	c.w.WriteHeader(status)
	_ = json.NewEncoder(c.w).Encode(v)
}

func (c *chatWriter) event(name string, v any) {
	data, _ := json.Marshal(v) // plain structs and checked json, cannot fail. and never a line break inside
	c.write("event: " + name + "\ndata: " + string(data) + "\n\n")
}

func (c *chatWriter) write(event string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.gone {
		return
	}
	c.extend()
	if !c.open {
		h := c.w.Header()
		h.Set("Content-Type", "text/event-stream")
		h.Set("Cache-Control", "no-store, no-transform") // no-transform: caddy must not compress it
		h.Set("X-Accel-Buffering", "no")                 // nginx must not collect it
		c.w.WriteHeader(http.StatusOK)
		c.open = true
	}
	_, err := c.w.Write([]byte(event))
	c.gone = err != nil || c.rc.Flush() != nil
}

// extend: the timeouts of the server are meant for short requests. the read one matters too, it would cancel
// the request in the middle of the answer
func (c *chatWriter) extend() {
	_ = c.rc.SetReadDeadline(time.Time{})
	deadline := time.Now().Add(chatWriteTimeout)
	if deadline.After(c.until) {
		deadline = c.until
	}
	_ = c.rc.SetWriteDeadline(deadline)
}

// heartbeat sends a comment while nothing else happens, clients skip those. returns how to stop it
func (c *chatWriter) heartbeat(every time.Duration) (stop func()) {
	c.extend()
	if !c.stream {
		_ = c.rc.SetWriteDeadline(time.Time{}) // nothing is written until the whole answer is there
		return func() {}
	}
	quit, ended := make(chan struct{}), make(chan struct{})
	go func() {
		defer close(ended)
		tick := time.NewTicker(every)
		defer tick.Stop()
		for {
			select {
			case <-tick.C:
				c.write(": still working\n\n")
			case <-quit:
				return
			}
		}
	}()
	return func() {
		close(quit)
		<-ended
	}
}
