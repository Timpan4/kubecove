package main

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"encoding/json"
	"reflect"
	"slices"
	"strings"
	"testing"
)

func pack(t *testing.T, files map[string]string) []byte {
	t.Helper()
	var archive bytes.Buffer
	zipped := gzip.NewWriter(&archive)
	writer := tar.NewWriter(zipped)
	for name, content := range files {
		header := &tar.Header{Name: "demo/" + name, Mode: 0o644, Size: int64(len(content))}
		if err := writer.WriteHeader(header); err != nil {
			t.Fatal(err)
		}
		if _, err := writer.Write([]byte(content)); err != nil {
			t.Fatal(err)
		}
	}
	if err := writer.Close(); err != nil {
		t.Fatal(err)
	}
	if err := zipped.Close(); err != nil {
		t.Fatal(err)
	}
	return archive.Bytes()
}

const chartYAML = "apiVersion: v2\nname: demo\nversion: 1.0.0\n"

func ask(t *testing.T, asked request) response {
	t.Helper()
	asked.Protocol = protocol
	body, err := json.Marshal(asked)
	if err != nil {
		t.Fatal(err)
	}
	return serve(bytes.NewReader(body))
}

func renderDemo(t *testing.T, files map[string]string, change func(*renderRequest)) response {
	t.Helper()
	files["Chart.yaml"] = cmpOr(files["Chart.yaml"], chartYAML)
	asked := &renderRequest{
		Chart: pack(t, files), KubeVersion: "v1.35.0", APIVersions: []string{"v1"},
		Release: releaseOptions{Name: "rel", Namespace: "apps", Revision: 4, IsUpgrade: true},
	}
	if change != nil {
		change(asked)
	}
	return ask(t, request{Render: asked})
}

func cmpOr(value, fallback string) string {
	if value == "" {
		return fallback
	}
	return value
}

func TestRenderUsesTheRealRevisionAndSeparatesHooksAndCRDs(t *testing.T) {
	answer := renderDemo(t, map[string]string{
		"values.yaml":            "size: 1\n",
		"crds/thing.yaml":        "apiVersion: apiextensions.k8s.io/v1\nkind: CustomResourceDefinition\nmetadata: {name: things.example.test}\n",
		"templates/NOTES.txt":    "Revision {{ .Release.Revision }}",
		"templates/config.yaml":  "apiVersion: v1\nkind: ConfigMap\nmetadata: {name: c-{{ .Release.Revision }}}\ndata: {size: \"{{ .Values.size }}\"}\n",
		"templates/migrate.yaml": "apiVersion: batch/v1\nkind: Job\nmetadata:\n  name: migrate\n  annotations: {helm.sh/hook: pre-upgrade, helm.sh/hook-weight: \"3\"}\n",
	}, func(asked *renderRequest) {
		asked.ValuesYAML = "size: 3\n"
		asked.BaseConfig = map[string]any{"size": 2, "kept": true}
	})
	if answer.Error != nil {
		t.Fatal(answer.Error)
	}
	render := answer.Render
	if !strings.Contains(render.Manifest, "name: c-4") || !strings.Contains(render.Manifest, `size: "3"`) {
		t.Errorf("manifest: %s", render.Manifest)
	}
	if strings.Contains(render.Manifest, "Job") || strings.Contains(render.Manifest, "CustomResourceDefinition") {
		t.Errorf("hooks and CRDs belong outside the manifest: %s", render.Manifest)
	}
	if len(render.Hooks) != 1 || render.Hooks[0].Weight != 3 || len(render.CRDs) != 1 || render.Notes != "Revision 4" {
		t.Errorf("hooks %v, CRDs %v, notes %q", render.Hooks, render.CRDs, render.Notes)
	}
	if render.Config["kept"] != true {
		t.Errorf("the current values were dropped: %v", render.Config)
	}
}

func TestLookupIsAskedForAndThenAnswered(t *testing.T) {
	files := map[string]string{
		"templates/secret.yaml": `{{- $old := lookup "v1" "Secret" .Release.Namespace "auth" }}
apiVersion: v1
kind: Secret
metadata: {name: auth}
data: {password: {{ required "no password" (get ($old.data | default dict) "password") }}}
`,
	}
	key := lookupKey{APIVersion: "v1", Kind: "Secret", Namespace: "apps", Name: "auth"}
	// The template fails without the answer. That must read as a question and not as an error.
	first := renderDemo(t, files, nil)
	if first.Error != nil || !slices.Equal(first.Render.LookupsNeeded, []lookupKey{key}) || first.Render.Manifest != "" {
		t.Fatalf("first answer: %+v", first)
	}
	second := renderDemo(t, files, func(asked *renderRequest) {
		asked.Lookups = []lookupAnswer{{lookupKey: key, Object: map[string]any{"data": map[string]any{"password": "a2VwdA=="}}}}
	})
	if second.Error != nil || !strings.Contains(second.Render.Manifest, "a2VwdA==") {
		t.Fatalf("second answer: %+v", second)
	}
	absent := renderDemo(t, files, func(asked *renderRequest) { asked.Lookups = []lookupAnswer{{lookupKey: key}} })
	if absent.Error == nil || absent.Error.Code != "template" {
		t.Fatalf("a missing Secret: %+v", absent)
	}
}

func TestRefusals(t *testing.T) {
	template := map[string]string{"templates/a.yaml": "apiVersion: v1\nkind: ConfigMap\nmetadata: {name: a}\n"}
	with := func(name, content string) map[string]string {
		return map[string]string{"templates/a.yaml": template["templates/a.yaml"], name: content}
	}
	for name, test := range map[string]struct {
		files  map[string]string
		change func(*renderRequest)
		code   string
	}{
		"missing dependency": {with("Chart.yaml", chartYAML+"dependencies: [{name: common, version: 2.x.x, repository: https://charts.example.test}]\n"), nil, "dependencies"},
		"library chart":      {with("Chart.yaml", chartYAML+"type: library\n"), nil, "chart"},
		"schema": {
			with("values.schema.json", `{"properties":{"size":{"type":"integer"}}}`),
			func(asked *renderRequest) { asked.ValuesYAML = "size: big" }, "schema",
		},
		// A reference to another address must never be fetched.
		"remote schema": {with("values.schema.json", `{"$ref":"https://schemas.example.test/a.json"}`), nil, "schema"},
		"kube version":  {with("Chart.yaml", chartYAML+"kubeVersion: \">=1.99.0\"\n"), nil, "kubeVersion"},
		"release name":  {template, func(asked *renderRequest) { asked.Release.Name = "Not Valid" }, "release"},
	} {
		t.Run(name, func(t *testing.T) {
			answer := renderDemo(t, test.files, test.change)
			if answer.Error == nil || answer.Error.Code != test.code {
				t.Fatalf("got %+v, want %s", answer.Error, test.code)
			}
		})
	}
}

func TestDecodeReadsYAMLAsHelmDoes(t *testing.T) {
	answer := ask(t, request{Decode: &decodeRequest{Manifests: []string{
		"---\n# Source: demo/templates/a.yaml\nkind: A\nmode: 0644\non: yes\n---\n# only a comment\n---\nkind: B\n", "kind: [",
	}}})
	first := answer.Decode.Manifests[0]
	if len(first) != 2 || first[0].Source != "demo/templates/a.yaml" || first[1].Object["kind"] != "B" {
		t.Fatalf("documents: %+v", first)
	}
	encoded, err := json.Marshal(first[0].Object)
	if err != nil {
		t.Fatal(err)
	}
	if string(encoded) != `{"kind":"A","mode":420,"true":true}` {
		t.Errorf("object: %s", encoded)
	}
	if second := answer.Decode.Manifests[1]; len(second) != 1 || second[0].Error == "" {
		t.Errorf("broken YAML: %+v", second)
	}
}

func TestPatchMergesListsByKeyAndRemovesDroppedFields(t *testing.T) {
	deployment := func(containers string) json.RawMessage {
		return json.RawMessage(`{"apiVersion":"apps/v1","kind":"Deployment","metadata":{"name":"a"},"spec":{"template":{"spec":{"containers":[` + containers + `]}}}}`)
	}
	answer := ask(t, request{Patch: &patchRequest{Objects: []patchInput{
		{
			Original: deployment(`{"name":"app","image":"a:1","tty":true}`),
			Modified: deployment(`{"name":"app","image":"a:2"}`),
			Current:  deployment(`{"name":"app","image":"a:1","tty":true},{"name":"injected","image":"mesh:1"}`),
		},
		{
			Original: json.RawMessage(`{"apiVersion":"example.test/v1","kind":"Thing","metadata":{"name":"a"},"spec":{"old":1}}`),
			Modified: json.RawMessage(`{"apiVersion":"example.test/v1","kind":"Thing","metadata":{"name":"a"},"spec":{"new":1}}`),
			Current:  json.RawMessage(`{"apiVersion":"example.test/v1","kind":"Thing","metadata":{"name":"a"},"spec":{"old":1,"live":1}}`),
		},
	}}})
	patches := answer.Patch.Patches
	if !patches[0].Strategic || patches[1].Strategic {
		t.Fatalf("patch types: %+v", patches)
	}
	var custom any
	if err := json.Unmarshal(patches[1].Patch, &custom); err != nil {
		t.Fatal(err)
	}
	if want := map[string]any{"spec": map[string]any{"new": 1.0, "old": nil}}; !reflect.DeepEqual(custom, want) {
		t.Errorf("merge patch: %v", custom)
	}
	builtin := string(patches[0].Patch)
	if strings.Contains(builtin, "mesh") || !strings.Contains(builtin, `"tty":null`) || !strings.Contains(builtin, `"image":"a:2"`) {
		t.Errorf("strategic patch: %s", builtin)
	}
}

func TestAnotherProtocolIsRefused(t *testing.T) {
	if answer := serve(strings.NewReader(`{"protocol":99,"inspect":{}}`)); answer.Error == nil || answer.Error.Code != "protocol" {
		t.Fatalf("got %+v", answer)
	}
}
