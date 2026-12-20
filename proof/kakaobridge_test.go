package kknet

import (
	"fmt"
	"testing"

	"github.com/libhwang50/kakaobridge/loco"
)

func TestReviewVectors(t *testing.T) {
	c := testClient()
	for _, id := range []int64{100, 300, 200, 300, 400, 50} {
		c.rememberBridged(7, id)
	}
	for _, m := range []int64{1, 49, 50, 51, 99, 100, 101, 199, 200, 250, 300, 350, 400, 401, 999} {
		id, ok := readReceiptTarget(c.bridged[7], m)
		fmt.Printf("VECTOR receipt %d %d %t\n", m, id, ok)
	}
	for _, tc := range []struct {
		text           string
		offset, length int
	}{
		{"안녕하세요", 0, 2}, {"가😀나", 1, 2}, {"가😀나", 3, 1}, {"<한&글>", 1, 3},
		{"ABC안녕", 2, 3}, {"한글", 0, 5}, {"별🌟빛", 0, 4},
	} {
		style := &loco.RichText{Bold: []loco.StyleRange{{Loc: tc.offset, Length: tc.length}}}
		fmt.Printf("VECTOR bold %s %d %d [%s]\n", tc.text, tc.offset, tc.length, styledHTML(tc.text, style))
	}
	c = testClient()
	for i := int64(1); i <= 20001; i++ {
		c.rememberBridged(7, i)
	}
	list := c.bridged[7]
	id, ok := readReceiptTarget(list, 20001)
	fmt.Printf("OBSERVED count=%d first=%d last=%d readTarget=%d found=%t\n", len(list), list[0], list[len(list)-1], id, ok)
}
