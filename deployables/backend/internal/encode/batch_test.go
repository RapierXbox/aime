package encode

import (
	"reflect"
	"slices"
	"testing"
)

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
