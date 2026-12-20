package continuity

import (
	"fmt"
	"os"
	"testing"
)

func TestReviewVectors(t *testing.T) {
	d := t.TempDir()
	if err := os.Chmod(d, 0700); err != nil {
		t.Fatal(err)
	}
	path := d + "/state.json"
	open := func() *Store {
		s, err := Open(path)
		if err != nil {
			t.Fatal(err)
		}
		return s
	}
	s := open()
	for _, op := range []struct {
		kind       string
		room, x, y int64
	}{
		{"commit", 1, 100, 0}, {"commit", 1, 100, 0}, {"commit", 1, 50, 0}, {"read", 1, 75, 0},
		{"read", 1, 40, 0}, {"commit", 2, 20, 0}, {"read", 2, 20, 0}, {"gap", 1, 110, 130},
		{"gap", 1, 125, 140}, {"resolve", 1, 120, 0}, {"reopen", 1, 0, 0}, {"reopen", 2, 0, 0},
		{"resolve", 1, 140, 0}, {"commit", 1, 140, 0}, {"read", 1, 140, 0}, {"reopen", 1, 0, 0},
		{"commit", 2, 9007199254740993, 0}, {"reopen", 2, 0, 0},
	} {
		var err error
		var changed bool
		switch op.kind {
		case "commit":
			changed, err = s.CommitMessage(op.room, op.x)
		case "read":
			changed, err = s.CommitReadWatermark(op.room, op.x)
		case "gap":
			err = s.RecordGap(op.room, op.x, op.y)
		case "resolve":
			err = s.ResolveGapThrough(op.room, op.x)
		case "reopen":
			s = open()
		}
		if err != nil {
			t.Fatal(err)
		}
		snapshot := s.Snapshot()
		var left, right int64
		for _, g := range snapshot.HistoryGaps {
			if g.ChatID == op.room {
				left, right = g.FromLogID, g.ToLogID
			}
		}
		fmt.Printf("VECTOR %s %d %d %d %t %d %d %d %d\n", op.kind, op.room, op.x, op.y, changed, snapshot.CommittedMax(op.room), s.ReadWatermark(op.room), left, right)
	}
}
