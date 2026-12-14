// gen-bolt writes a BoltDB fixture exercising the page layouts the crane-migrate reader
// must handle (branch pages, overflow pages, inline and nested buckets), plus a JSON
// file with the expected content. Usage: go run . <out.db> <expected.json>
package main

import (
	"encoding/binary"
	"encoding/json"
	"fmt"
	"os"
	"strings"

	bolt "go.etcd.io/bbolt"
)

func itob(v int) []byte {
	b := make([]byte, 8)
	binary.BigEndian.PutUint64(b, uint64(v))
	return b
}

func main() {
	if len(os.Args) != 3 {
		fmt.Fprintln(os.Stderr, "usage: gen-bolt <out.db> <expected.json>")
		os.Exit(2)
	}
	_ = os.Remove(os.Args[1])
	db, err := bolt.Open(os.Args[1], 0o600, &bolt.Options{PageSize: 4096})
	if err != nil {
		panic(err)
	}
	expected := map[string]map[string]string{}
	put := func(b *bolt.Bucket, path string, k, v []byte) {
		if err := b.Put(k, v); err != nil {
			panic(err)
		}
		if expected[path] == nil {
			expected[path] = map[string]string{}
		}
		expected[path][fmt.Sprintf("%x", k)] = string(v)
	}
	err = db.Update(func(tx *bolt.Tx) error {
		// Many records: forces branch pages. Keys are 8-byte big-endian ids.
		users, _ := tx.CreateBucket([]byte("users"))
		for i := 1; i <= 600; i++ {
			put(users, "users", itob(i), []byte(fmt.Sprintf(`{"Id":%d,"Username":"user-%03d","Role":2}`, i, i)))
		}
		// A value larger than a page: overflow pages.
		big, _ := tx.CreateBucket([]byte("stacks"))
		put(big, "stacks", itob(1), []byte(`{"Id":1,"Blob":"`+strings.Repeat("x", 20000)+`"}`))
		// Small bucket stored inline in its parent's leaf.
		ver, _ := tx.CreateBucket([]byte("version"))
		put(ver, "version", []byte("VERSION"), []byte(`{"SchemaVersion":"2.45.0","Edition":1}`))
		// Nested bucket.
		outer, _ := tx.CreateBucket([]byte("outer"))
		inner, _ := outer.CreateBucket([]byte("inner"))
		put(inner, "outer/inner", []byte("k"), []byte("v"))
		put(outer, "outer", []byte("plain"), []byte("value"))
		return nil
	})
	if err != nil {
		panic(err)
	}
	// A second transaction so both meta pages are in use.
	err = db.Update(func(tx *bolt.Tx) error {
		put(tx.Bucket([]byte("version")), "version", []byte("INSTANCE_ID"), []byte(`"fixture"`))
		return nil
	})
	if err != nil {
		panic(err)
	}
	if err := db.Close(); err != nil {
		panic(err)
	}
	out, _ := json.MarshalIndent(expected, "", " ")
	if err := os.WriteFile(os.Args[2], out, 0o644); err != nil {
		panic(err)
	}
}
