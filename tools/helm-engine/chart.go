package main

import (
	"bytes"
	"errors"
	"fmt"
	"regexp"

	chart "helm.sh/helm/v4/pkg/chart/v2"
	"helm.sh/helm/v4/pkg/chart/v2/loader"
)

type inspectRequest struct {
	// Chart is the packaged chart (.tgz). encoding/json reads it as base64.
	Chart []byte `json:"chart"`
}

type chartFacts struct {
	Name        string `json:"name"`
	Version     string `json:"version"`
	AppVersion  string `json:"appVersion,omitempty"`
	Description string `json:"description,omitempty"`
	KubeVersion string `json:"kubeVersion,omitempty"`
	Deprecated  bool   `json:"deprecated"`
	// Dependencies lists what Chart.yaml declares. A dependency that is not packaged is missing.
	Dependencies []dependencyFact `json:"dependencies"`
	// CRDs names the files below crds/, subcharts included.
	CRDs []string `json:"crds"`
	// UsesLookup is true when a template calls lookup.
	UsesLookup bool `json:"usesLookup"`
}

type dependencyFact struct {
	Name       string `json:"name"`
	Version    string `json:"version,omitempty"`
	Repository string `json:"repository,omitempty"`
	Missing    bool   `json:"missing"`
}

type inspectResponse struct {
	Chart chartFacts `json:"chart"`
	// ValuesYAML is values.yaml with its comments.
	ValuesYAML string `json:"valuesYaml"`
	Schema     string `json:"schema,omitempty"`
	Readme     string `json:"readme,omitempty"`
}

func inspect(asked *inspectRequest) (*inspectResponse, *engineError) {
	loaded, failure := load(asked.Chart)
	if failure != nil {
		return nil, failure
	}
	answer := &inspectResponse{Chart: facts(loaded), Schema: string(loaded.Schema)}
	for _, file := range loaded.Raw {
		switch file.Name {
		case "values.yaml":
			answer.ValuesYAML = string(file.Data)
		case "README.md":
			answer.Readme = string(file.Data)
		}
	}
	return answer, nil
}

func load(archive []byte) (*chart.Chart, *engineError) {
	loaded, err := loader.LoadArchive(bytes.NewReader(archive))
	if err != nil {
		return nil, fail("chart", err)
	}
	if err := loaded.Validate(); err != nil {
		return nil, fail("chart", err)
	}
	if kind := loaded.Metadata.Type; kind != "" && kind != "application" {
		return nil, fail("chart", fmt.Errorf("%s charts are not installable", kind))
	}
	return loaded, nil
}

func facts(loaded *chart.Chart) chartFacts {
	metadata := loaded.Metadata
	answer := chartFacts{
		Name: metadata.Name, Version: metadata.Version, AppVersion: metadata.AppVersion,
		Description: metadata.Description, KubeVersion: metadata.KubeVersion, Deprecated: metadata.Deprecated,
		Dependencies: []dependencyFact{}, CRDs: []string{}, UsesLookup: usesLookup(loaded),
	}
	packaged := map[string]bool{}
	for _, dependency := range loaded.Dependencies() {
		packaged[dependency.Name()] = true
	}
	for _, dependency := range metadata.Dependencies {
		answer.Dependencies = append(answer.Dependencies, dependencyFact{
			Name: dependency.Name, Version: dependency.Version, Repository: dependency.Repository,
			Missing: !packaged[dependency.Name],
		})
	}
	for _, crd := range loaded.CRDObjects() {
		answer.CRDs = append(answer.CRDs, crd.Filename)
	}
	return answer
}

func missingDependencies(loaded *chart.Chart) error {
	var missing []error
	for _, dependency := range facts(loaded).Dependencies {
		if dependency.Missing {
			missing = append(missing, fmt.Errorf("%s %s", dependency.Name, dependency.Version))
		}
	}
	return errors.Join(missing...)
}

var lookupCall = regexp.MustCompile(`\{\{[^}]*\blookup\b`)

func usesLookup(loaded *chart.Chart) bool {
	for _, template := range loaded.Templates {
		if lookupCall.Match(template.Data) {
			return true
		}
	}
	for _, dependency := range loaded.Dependencies() {
		if usesLookup(dependency) {
			return true
		}
	}
	return false
}
