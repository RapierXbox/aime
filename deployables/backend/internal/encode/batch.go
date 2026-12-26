package encode

import "sort"

// the parts of the onnx backend that need neither cgo nor a model, so they are tested everywhere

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
