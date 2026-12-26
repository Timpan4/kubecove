package main

import (
	"regexp"
	"strings"

	"sigs.k8s.io/yaml"
)

// decodeRequest asks for the objects of rendered or stored manifests. Helm reads YAML 1.1, where
// `0644` is octal and `yes` is a boolean, so another YAML parser would change objects.
type decodeRequest struct {
	Manifests []string `json:"manifests"`
}

type decodeResponse struct {
	// Manifests has one list for each manifest, in the same order.
	Manifests [][]decodedObject `json:"manifests"`
}

type decodedObject struct {
	// Source is the template named in the `# Source:` comment.
	Source string         `json:"source,omitempty"`
	Object map[string]any `json:"object,omitempty"`
	Error  string         `json:"error,omitempty"`
}

// The separator that Helm's own SplitManifests uses.
var documentSeparator = regexp.MustCompile(`(?:^|\s*\n)---\s*`)

func decode(asked *decodeRequest) (*decodeResponse, *engineError) {
	answer := &decodeResponse{Manifests: make([][]decodedObject, 0, len(asked.Manifests))}
	for _, manifest := range asked.Manifests {
		objects := []decodedObject{}
		for _, document := range documentSeparator.Split(strings.TrimSpace(manifest), -1) {
			decoded := decodedObject{Source: sourceOf(document)}
			if err := yaml.Unmarshal([]byte(document), &decoded.Object); err != nil {
				decoded.Error = err.Error()
			} else if len(decoded.Object) == 0 {
				continue
			}
			objects = append(objects, decoded)
		}
		answer.Manifests = append(answer.Manifests, objects)
	}
	return answer, nil
}

func sourceOf(document string) string {
	line, _, _ := strings.Cut(document, "\n")
	source, found := strings.CutPrefix(line, "# Source: ")
	if !found {
		return ""
	}
	return strings.TrimSpace(source)
}
