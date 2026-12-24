package httpapi

import (
	"context"
	"errors"
	"net/http"
	"time"

	"github.com/rapierxbox/aime/backend/internal/billing"
	"github.com/rapierxbox/aime/backend/internal/encode"
)

const (
	maxInferBody  = 4 << 20 // ~2MiB worst case input + json headroom
	chargeTimeout = 5 * time.Second
)

// runInference: precheck -> slot + timeout -> metric -> charge. the only place a model gets called.
// texts is the batch size, only used for metrics
func (s *Server) runInference(ctx context.Context, accountID int64, kind encode.Kind, texts int, fn func(ctx context.Context) (encode.Usage, error)) (billing.Receipt, error) {
	if err := s.precheck(ctx, accountID, kind); err != nil {
		return billing.Receipt{}, err
	}

	inferCtx, cancel := context.WithTimeout(ctx, s.Cfg.InferTimeout)
	defer cancel()

	start := time.Now()
	observe := func(err error) {
		s.Metrics.ObserveInference(string(kind), s.Encoder.Info().Backend, inferOutcome(err), time.Since(start))
	}
	release, err := s.acquireInferSlot(inferCtx, kind)
	if err != nil {
		observe(err)
		return billing.Receipt{}, err
	}
	// held until the charge is booked, so an account overdraws by the calls that run at once and no more
	defer release()

	// again: a burst of parallel calls all passed the first check on the same balance
	if err := s.precheck(ctx, accountID, kind); err != nil {
		return billing.Receipt{}, err
	}
	usage, err := fn(inferCtx)
	observe(err)
	if err != nil {
		if errors.Is(err, context.Canceled) && usage.InputTokens > 0 {
			_, _ = s.charge(ctx, accountID, kind, usage) // hanging up does not make the finished part free
		}
		return billing.Receipt{}, err
	}
	s.Metrics.ObserveBatch(string(kind), texts, usage.InputTokens)

	receipt, err := s.charge(ctx, accountID, kind, usage)
	if err != nil {
		return billing.Receipt{}, nil // result still goes out, a 500 would just make them redo the compute
	}
	return receipt, nil
}

func (s *Server) precheck(ctx context.Context, accountID int64, kind encode.Kind) error {
	err := s.Billing.Precheck(ctx, accountID)
	if errors.Is(err, billing.ErrInsufficientCredits) {
		s.Metrics.IncRejected(string(kind))
	}
	return err
}

// charge books the usage even if the client disconnected
func (s *Server) charge(ctx context.Context, accountID int64, kind encode.Kind, usage encode.Usage) (billing.Receipt, error) {
	chargeCtx, cancel := context.WithTimeout(context.WithoutCancel(ctx), chargeTimeout)
	defer cancel()
	receipt, err := s.Billing.Charge(chargeCtx, accountID, kind, s.Encoder.Info(), usage)
	if err != nil {
		s.Metrics.IncChargeFailure(string(kind))
		s.Log.Error("charging failed, usage not booked", "error", err, "account_id", accountID, "kind", kind, "input_tokens", usage.InputTokens)
		return billing.Receipt{}, err
	}
	s.Metrics.AddCharged(string(kind), receipt.CostMicrocredits)
	return receipt, nil
}

func (s *Server) acquireInferSlot(ctx context.Context, kind encode.Kind) (release func(), err error) {
	wait := time.Now()
	defer func() { s.Metrics.ObserveQueueWait(string(kind), time.Since(wait)) }()
	select {
	case s.inferSem <- struct{}{}:
		s.Metrics.InferInflight(1)
		return func() {
			<-s.inferSem
			s.Metrics.InferInflight(-1)
		}, nil
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

func inferOutcome(err error) string {
	switch {
	case err == nil:
		return "ok"
	case errors.Is(err, context.DeadlineExceeded):
		return "timeout"
	default:
		return "error"
	}
}

func (s *Server) writeInferError(w http.ResponseWriter, err error) {
	switch {
	case errors.Is(err, context.Canceled):
		w.WriteHeader(statusClientGone)
	case errors.Is(err, billing.ErrInsufficientCredits):
		s.writeError(w, http.StatusPaymentRequired, "insufficient credits")
	case errors.Is(err, context.DeadlineExceeded):
		s.writeError(w, http.StatusGatewayTimeout, "inference timeout")
	case errors.Is(err, encode.ErrNotImplemented):
		s.writeError(w, http.StatusNotImplemented, "backend not available")
	default:
		s.Log.Error("inference failed", "error", err)
		s.writeError(w, http.StatusInternalServerError, "internal")
	}
}

type usageRes struct {
	InputTokens         int   `json:"input_tokens"`
	CostMicrocredits    int64 `json:"cost_microcredits"`
	BalanceMicrocredits int64 `json:"balance_microcredits"`
}

func newUsageRes(usage encode.Usage, receipt billing.Receipt) usageRes {
	return usageRes{
		InputTokens:         usage.InputTokens,
		CostMicrocredits:    receipt.CostMicrocredits,
		BalanceMicrocredits: receipt.BalanceMicrocredits,
	}
}
