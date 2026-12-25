// Command helm-engine renders Helm charts for KubeCove (ADR 0050).
//
// It reads one JSON request from stdin and writes one JSON response to stdout. It takes no
// arguments besides "version" and "licenses", reads no file and no environment, and opens no connection.
// KubeCove reads the cluster, stores the release and applies the objects itself.
package main

import (
	"bytes"
	_ "embed"
	"encoding/json"
	"fmt"
	"io"
	"log"
	"log/slog"
	"os"
	"runtime/debug"
)

// protocol changes with every incompatible change of the request or the response. KubeCove
// refuses another number.
const protocol = 1

const (
	maxRequestBytes = 96 << 20
	// The garbage collector works harder above the soft limit. The process dies at the hard one, on
	// the systems that have one.
	softMemoryLimit = 512 << 20
	hardMemoryLimit = 1 << 30
)

type request struct {
	Protocol int             `json:"protocol"`
	Inspect  *inspectRequest `json:"inspect,omitempty"`
	Render   *renderRequest  `json:"render,omitempty"`
	Decode   *decodeRequest  `json:"decode,omitempty"`
	Patch    *patchRequest   `json:"patch,omitempty"`
}

type response struct {
	Protocol int              `json:"protocol"`
	Inspect  *inspectResponse `json:"inspect,omitempty"`
	Render   *renderResponse  `json:"render,omitempty"`
	Decode   *decodeResponse  `json:"decode,omitempty"`
	Patch    *patchResponse   `json:"patch,omitempty"`
	Error    *engineError     `json:"error,omitempty"`
	// Warnings from the Helm libraries, such as a table replaced by a plain value.
	Warnings []string `json:"warnings,omitempty"`
}

type engineError struct {
	Code    string `json:"code"`
	Message string `json:"message"`
}

func (e *engineError) Error() string { return e.Message }

func fail(code string, err error) *engineError {
	return &engineError{Code: code, Message: err.Error()}
}

// licenses holds the license of every module that is compiled in. scripts/helm-engine.mjs writes it.
//
//go:embed LICENSES.txt
var licenses string

func main() {
	debug.SetMemoryLimit(softMemoryLimit)
	if err := limitMemory(hardMemoryLimit); err != nil {
		fmt.Fprintln(os.Stderr, "cannot limit the memory:", err)
		os.Exit(3)
	}
	if len(os.Args) == 2 && os.Args[1] == "version" {
		fmt.Printf("{\"protocol\":%d,\"helm\":%q}\n", protocol, helmVersion())
		return
	}
	if len(os.Args) == 2 && os.Args[1] == "licenses" {
		fmt.Print(licenses)
		return
	}
	if len(os.Args) != 1 {
		fmt.Fprintln(os.Stderr, "usage: helm-engine [version|licenses]")
		os.Exit(2)
	}
	if err := json.NewEncoder(os.Stdout).Encode(serve(os.Stdin)); err != nil {
		os.Exit(1)
	}
}

func serve(input io.Reader) (answer response) {
	var warnings bytes.Buffer
	log.SetFlags(0)
	log.SetOutput(&warnings)
	slog.SetDefault(slog.New(slog.NewTextHandler(&warnings, &slog.HandlerOptions{
		Level: slog.LevelWarn,
		ReplaceAttr: func(_ []string, attr slog.Attr) slog.Attr {
			if attr.Key == slog.TimeKey || attr.Key == slog.LevelKey {
				return slog.Attr{}
			}
			return attr
		},
	})))
	defer func() {
		if cause := recover(); cause != nil {
			answer = response{Error: fail("internal", fmt.Errorf("the Helm engine failed: %v", cause))}
		}
		answer.Protocol = protocol
		for line := range bytes.Lines(warnings.Bytes()) {
			if text := string(bytes.TrimSpace(line)); text != "" {
				answer.Warnings = append(answer.Warnings, text)
			}
		}
	}()

	body, err := io.ReadAll(io.LimitReader(input, maxRequestBytes+1))
	if err != nil {
		return response{Error: fail("request", err)}
	}
	if len(body) > maxRequestBytes {
		return response{Error: fail("request", fmt.Errorf("the request is larger than %d bytes", maxRequestBytes))}
	}
	var asked request
	if err := json.Unmarshal(body, &asked); err != nil {
		return response{Error: fail("request", err)}
	}
	if asked.Protocol != protocol {
		return response{Error: fail("protocol", fmt.Errorf("protocol %d is not supported", asked.Protocol))}
	}
	var failure *engineError
	switch {
	case asked.Inspect != nil:
		answer.Inspect, failure = inspect(asked.Inspect)
	case asked.Render != nil:
		answer.Render, failure = render(asked.Render)
	case asked.Decode != nil:
		answer.Decode, failure = decode(asked.Decode)
	case asked.Patch != nil:
		answer.Patch, failure = threeWayPatches(asked.Patch)
	default:
		failure = fail("request", fmt.Errorf("the request names no operation"))
	}
	answer.Error = failure
	return answer
}

// helmVersion is the version of the Helm module that is compiled in.
func helmVersion() string {
	if info, ok := debug.ReadBuildInfo(); ok {
		for _, module := range info.Deps {
			if module.Path == "helm.sh/helm/v4" {
				return module.Version
			}
		}
	}
	return "unknown"
}
