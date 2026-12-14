// gen-portainer writes a small data store shaped like the reference product's
// (bucket names and JSON field names from its public API documentation), in clear and
// encrypted form, to test the crane-migrate importer. No third-party data is used.
//
// Usage: go run . <out-dir>   (writes portainer.db, portainer.edb, secret.key)
package main

import (
	"crypto/aes"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/x509"
	"encoding/pem"
	"crypto/cipher"
	"crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"os"
	"path/filepath"

	bolt "go.etcd.io/bbolt"
	"golang.org/x/crypto/bcrypt"
)

func itob(v int) []byte {
	b := make([]byte, 8)
	binary.BigEndian.PutUint64(b, uint64(v))
	return b
}

type rec struct {
	bucket string
	key    []byte
	value  any
}

func records(hash string) []rec {
	return []rec{
		{"version", []byte("VERSION"), map[string]any{"SchemaVersion": "2.45.0", "Edition": 1, "InstanceID": "11111111-2222-3333-4444-555555555555"}},
		{"users", itob(1), map[string]any{"Id": 1, "Username": "admin", "Password": hash, "Role": 1, "TokenIssueAt": 1700000000}},
		{"users", itob(2), map[string]any{"Id": 2, "Username": "alice", "Password": hash, "Role": 2}},
		{"users", itob(3), map[string]any{"Id": 3, "Username": "sso-bob", "Password": "", "Role": 2}},
		{"teams", itob(1), map[string]any{"Id": 1, "Name": "ops"}},
		{"team_membership", itob(1), map[string]any{"Id": 1, "UserID": 2, "TeamID": 1, "Role": 1}},
		{"team_membership", itob(2), map[string]any{"Id": 2, "UserID": 3, "TeamID": 1, "Role": 2}},
		{"tags", itob(1), map[string]any{"ID": 1, "Name": "prod", "Endpoints": map[string]bool{"1": true}, "EndpointGroups": map[string]bool{}}},
		{"endpoint_groups", itob(1), map[string]any{"Id": 1, "Name": "Unassigned", "Description": "Unassigned environments", "TagIds": []int{}, "UserAccessPolicies": map[string]any{}, "TeamAccessPolicies": map[string]any{}}},
		{"endpoint_groups", itob(2), map[string]any{"Id": 2, "Name": "edge", "Description": "", "TagIds": []int{1}, "UserAccessPolicies": map[string]any{}, "TeamAccessPolicies": map[string]any{"1": map[string]int{"RoleId": 0}}}},
		{"endpoints", itob(1), map[string]any{"Id": 1, "Name": "local", "Type": 1, "URL": "unix:///var/run/docker.sock", "PublicURL": "", "GroupId": 1, "TagIds": []int{1},
			"TLSConfig": map[string]any{"TLS": false}, "UserAccessPolicies": map[string]any{"2": map[string]int{"RoleId": 0}}, "TeamAccessPolicies": map[string]any{}}},
		{"endpoints", itob(3), map[string]any{"Id": 3, "Name": "remote", "Type": 1, "URL": "tcp://10.0.0.5:2376", "PublicURL": "10.0.0.5", "GroupId": 2, "TagIds": []int{},
			"TLSConfig": map[string]any{"TLS": true, "TLSSkipVerify": false, "TLSCACert": "/data/tls/3/ca.pem", "TLSCert": "/data/tls/3/cert.pem", "TLSKey": "/data/tls/3/key.pem"}}},
		{"endpoints", itob(2), map[string]any{"Id": 2, "Name": "via-agent", "Type": 2, "URL": "tcp://agent.internal:9001", "GroupId": 1,
			"TLSConfig": map[string]any{"TLS": true, "TLSSkipVerify": true}}},
		{"endpoints", itob(4), map[string]any{"Id": 4, "Name": "aci", "Type": 3, "URL": ""}},
		{"endpoints", itob(5), map[string]any{"Id": 5, "Name": "k8s", "Type": 5, "URL": "https://kubernetes.default.svc", "GroupId": 1}},
		{"api_key", itob(1), map[string]any{"id": 1, "userId": 2, "description": "ci", "prefix": "ptr_abc", "dateCreated": 1700000100, "lastUsed": 0, "digest": "q1MKE+RZFJgrefm34/uplM/R8/si9xzqGvvwK0YMbR0="}},
		{"registries", itob(1), map[string]any{"Id": 1, "Name": "private", "Type": 3, "URL": "registry.internal:5000", "BaseURL": "", "Authentication": true, "Username": "puller", "Password": "fixture-registry-pass",
			"RegistryAccesses": map[string]any{"1": map[string]any{"UserAccessPolicies": map[string]any{"2": map[string]any{"RoleId": 0}}, "TeamAccessPolicies": map[string]any{}, "Namespaces": []string{}}}}},
		{"stacks", itob(1), map[string]any{"Id": 1, "Name": "web", "Type": 2, "EndpointId": 1, "EntryPoint": "docker-compose.yml", "Env": []map[string]string{{"name": "TAG", "value": "1.2"}},
			"ProjectPath": "/data/compose/1", "CreatedBy": "admin", "CreationDate": 1700000200, "Status": 1}},
		{"stacks", itob(2), map[string]any{"Id": 2, "Name": "manifests", "Type": 3, "EndpointId": 5, "EntryPoint": "", "Namespace": "apps",
			"ProjectPath": "/data/compose/2", "CreatedBy": "admin", "CreationDate": 1700000300, "Status": 1}},
		{"resource_control", itob(1), map[string]any{"Id": 1, "ResourceId": "1_web", "SubResourceIds": []string{}, "Type": 6,
			"UserAccesses": []map[string]int{{"UserId": 2, "AccessLevel": 1}}, "TeamAccesses": []map[string]int{}, "Public": false, "AdministratorsOnly": false, "System": false}},
		{"resource_control", itob(2), map[string]any{"Id": 2, "ResourceId": "c0ffee", "SubResourceIds": []string{}, "Type": 1,
			"UserAccesses": []map[string]int{}, "TeamAccesses": []map[string]int{{"TeamId": 1, "AccessLevel": 1}}, "Public": false, "AdministratorsOnly": false, "System": false}},
		{"settings", []byte("SETTINGS"), map[string]any{"AuthenticationMethod": 2, "LDAPSettings": map[string]any{
			"AnonymousMode": false, "ReaderDN": "cn=reader,dc=example,dc=org", "Password": "fixture-ldap-pass",
			"URLs": []string{"ldap.internal:389"}, "TLSConfig": map[string]any{"TLS": false, "TLSSkipVerify": false, "TLSCACert": "/data/tls/ldap_ca.pem"}, "StartTLS": true,
			"SearchSettings": []map[string]string{{"BaseDN": "ou=people,dc=example,dc=org", "Filter": "(objectClass=inetOrgPerson)", "UserNameAttribute": "uid"}},
			"GroupSearchSettings": []map[string]string{{"GroupBaseDN": "ou=groups,dc=example,dc=org", "GroupFilter": "(objectClass=groupOfNames)", "GroupAttribute": "member"}},
			"AutoCreateUsers": true}}},
		{"resource_control", itob(3), map[string]any{"Id": 3, "ResourceId": "1", "Type": 8, "UserAccesses": nil, "TeamAccesses": nil, "Public": true}},
	}
}

func write(path string, enc cipher.AEAD, recs []rec) {
	_ = os.Remove(path)
	db, err := bolt.Open(path, 0o600, nil)
	if err != nil {
		panic(err)
	}
	err = db.Update(func(tx *bolt.Tx) error {
		for _, r := range recs {
			b, err := tx.CreateBucketIfNotExists([]byte(r.bucket))
			if err != nil {
				return err
			}
			v, _ := json.Marshal(r.value)
			if enc != nil {
				nonce := make([]byte, enc.NonceSize())
				_, _ = rand.Read(nonce)
				v = enc.Seal(nonce, nonce, v, nil)
			}
			if err := b.Put(r.key, v); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		panic(err)
	}
	if err := db.Close(); err != nil {
		panic(err)
	}
}

func main() {
	out := os.Args[1]
	hash, err := bcrypt.GenerateFromPassword([]byte("fixture-password-1"), 10)
	if err != nil {
		panic(err)
	}
	recs := records(string(hash))
	write(filepath.Join(out, "portainer.db"), nil, recs)
	keyFile := []byte("fixture-secret\n")
	_ = os.WriteFile(filepath.Join(out, "secret.key"), keyFile, 0o600)
	key := sha256.Sum256(keyFile)
	block, _ := aes.NewCipher(key[:])
	gcm, _ := cipher.NewGCM(block)
	write(filepath.Join(out, "portainer.edb"), gcm, recs)
	// Agent signing key: SEC1 DER under a generic PEM label.
	priv, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	der, _ := x509.MarshalECPrivateKey(priv)
	_ = os.WriteFile(filepath.Join(out, "portainer.key"), pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: der}), 0o600)
	// Stack files and TLS material referenced by the records.
	_ = os.MkdirAll(filepath.Join(out, "compose/1"), 0o755)
	_ = os.WriteFile(filepath.Join(out, "compose/1/docker-compose.yml"), []byte("services:\n  app:\n    image: alpine:${TAG}\n"), 0o644)
	_ = os.WriteFile(filepath.Join(out, "compose/1/stack.env"), []byte("TAG=1.2\n"), 0o644)
	_ = os.MkdirAll(filepath.Join(out, "compose/2"), 0o755)
	_ = os.WriteFile(filepath.Join(out, "compose/2/k8s-deployment.yml"), []byte("apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: cfg\n"), 0o644)
	_ = os.MkdirAll(filepath.Join(out, "tls"), 0o755)
	_ = os.WriteFile(filepath.Join(out, "tls/ldap_ca.pem"), []byte("-----BEGIN CERTIFICATE-----\nZml4dHVyZQ==\n-----END CERTIFICATE-----\n"), 0o600)
	_ = os.MkdirAll(filepath.Join(out, "tls/3"), 0o755)
	for _, f := range []string{"ca.pem", "cert.pem", "key.pem"} {
		_ = os.WriteFile(filepath.Join(out, "tls/3", f), []byte("-----BEGIN PLACEHOLDER-----\n"+f+"\n-----END PLACEHOLDER-----\n"), 0o600)
	}
}
