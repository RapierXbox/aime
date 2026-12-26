package llm

import "golang.org/x/text/unicode/norm"

const (
	perPrice = 1_000_000 // prices are per million tokens

	// what a backend puts around the text: roles, its own system lines
	overheadTokens        = 1024
	overheadMessageTokens = 16

	// no call gets near it. keeps a nonsense usage from overflowing, see maxLLMPrice in config
	maxTokens = 10_000_000
)

// inputBound is never below what the backend counts: a token is at least one byte of the text
func inputBound(req Request) int64 {
	n := overheadTokens + textBound(req.System)
	for _, msg := range req.Messages {
		n += overheadMessageTokens + textBound(msg.Text)
	}
	return int64(n)
}

// textBound: some tokenizers rewrite the text first (nfkc), and a few letters grow a lot by that
func textBound(s string) int { return max(len(s), len(norm.NFKC.String(s))) }

// WorstCost is the most a call can cost, that much is put on hold before it starts
func (m *Model) WorstCost(req Request) int64 {
	_, cost := m.Cost(req, Result{Started: true})
	return cost
}

// Cost is what a call that is over costs. what the backend did not report is booked as the most it can be:
// thinking is not visible to us, so counting the text we got would be too little
func (m *Model) Cost(req Request, res Result) (Usage, int64) {
	if res.Free {
		return Usage{}, 0
	}
	u := Usage{Input: clamp(res.Usage.Input), Output: clamp(res.Usage.Output), CacheRead: clamp(res.Usage.CacheRead), CacheWrite: clamp(res.Usage.CacheWrite)}
	total := u.Input*m.InputPrice + u.CacheRead*m.CacheReadPrice + u.CacheWrite*m.CacheWritePrice
	if u.input() == 0 {
		u.Input = inputBound(req)
		total = u.Input * max(m.InputPrice, m.CacheReadPrice, m.CacheWritePrice)
	}
	if u.Output == 0 && res.Started {
		u.Output = req.MaxTokens
	}
	total += u.Output * m.OutputPrice
	return u, (total + perPrice - 1) / perPrice
}

func clamp(tokens int64) int64 { return min(max(tokens, 0), maxTokens) }
