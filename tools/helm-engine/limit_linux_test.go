package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"os"
	"os/exec"
	"strings"
	"syscall"
	"testing"
)

const childVariable = "HELM_ENGINE_TEST_CHILD"

// TestMain lets a test start this program as KubeCove does, with its memory limits.
func TestMain(m *testing.M) {
	if os.Getenv(childVariable) != "" {
		main()
		return
	}
	os.Exit(m.Run())
}

// serveInChild returns the answer, or false when the process ran out of memory, and its largest
// resident memory.
func serveInChild(t *testing.T, asked request) (response, bool, int64) {
	t.Helper()
	asked.Protocol = protocol
	body, err := json.Marshal(asked)
	if err != nil {
		t.Fatal(err)
	}
	command := exec.Command(os.Args[0])
	command.Env = []string{childVariable + "=1"}
	command.Stdin = bytes.NewReader(body)
	output, err := command.Output()
	peak := command.ProcessState.SysUsage().(*syscall.Rusage).Maxrss * 1024
	var exit *exec.ExitError
	// The Go runtime words a failed allocation in several ways and always ends with this code. An
	// error that the engine reports ends with 0.
	if errors.As(err, &exit) && exit.ExitCode() == 2 {
		return response{}, false, peak
	}
	if err != nil {
		t.Fatal(err)
	}
	var answer response
	if err := json.Unmarshal(output, &answer); err != nil {
		t.Fatal(err)
	}
	return answer, true, peak
}

func demoRequest(t *testing.T, files map[string]string, values string) request {
	t.Helper()
	files["Chart.yaml"] = chartYAML
	return request{Render: &renderRequest{
		Chart: pack(t, files), KubeVersion: "v1.35.0", APIVersions: []string{"v1"}, ValuesYAML: values,
		Release: releaseOptions{Name: "rel", Namespace: "apps", Revision: 1},
	}}
}

func TestTheProcessDiesAtItsMemoryLimit(t *testing.T) {
	const template = "templates/config.yaml"
	megabyte := strings.Repeat("x", 1<<20)
	for name, asked := range map[string]request{
		"a template that doubles a string": demoRequest(t, map[string]string{
			template: `{{ $s := "x" }}{{ range until 32 }}{{ $s = print $s $s }}{{ end }}{{ len $s }}`,
		}, ""),
		// The YAML library limits how many aliases a document expands, not how large each one is.
		"values with aliases of a large text": demoRequest(t, map[string]string{template: "a: 1\n"},
			"text: &text "+megabyte+"\nlist: ["+strings.Repeat("*text, ", 3000)+"]\n"),
		"a chart with such values": demoRequest(t, map[string]string{
			template:      "a: 1\n",
			"values.yaml": "text: &text " + megabyte + "\nlist: [" + strings.Repeat("*text, ", 3000) + "]\n",
		}, ""),
	} {
		t.Run(name, func(t *testing.T) {
			_, survived, peak := serveInChild(t, asked)
			if survived {
				t.Error("the process survived")
			}
			// The program itself and its stacks are not in the limit.
			if peak > hardMemoryLimit+256<<20 {
				t.Errorf("%d MiB resident", peak>>20)
			}
		})
	}
}

func TestALargeChartFitsInTheMemoryLimit(t *testing.T) {
	files := map[string]string{"templates/config.yaml": "apiVersion: v1\nkind: ConfigMap\nmetadata: {name: a}\ndata: {size: \"{{ len (.Files.Get \"files/a\") }}\"}\n"}
	// More than any release record can hold after compression.
	files["files/a"] = strings.Repeat("0123456789abcdef", 1<<20)
	answer, survived, peak := serveInChild(t, demoRequest(t, files, ""))
	if !survived || answer.Error != nil || answer.Render == nil {
		t.Fatalf("survived: %v, answer: %+v", survived, answer.Error)
	}
	t.Logf("%d MiB resident", peak>>20)
}
