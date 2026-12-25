package main

import (
	"errors"
	"fmt"
	"path"
	"strings"
	"text/template"

	"helm.sh/helm/v4/pkg/chart/common"
	"helm.sh/helm/v4/pkg/chart/common/util"
	chart "helm.sh/helm/v4/pkg/chart/v2"
	"helm.sh/helm/v4/pkg/chart/v2/loader"
	chartutil "helm.sh/helm/v4/pkg/chart/v2/util"
	"helm.sh/helm/v4/pkg/engine"
	release "helm.sh/helm/v4/pkg/release/v1"
	releaseutil "helm.sh/helm/v4/pkg/release/v1/util"
)

const notesFile = "NOTES.txt"

type renderRequest struct {
	Chart []byte `json:"chart"`
	// ValuesYAML is what the user wrote.
	ValuesYAML string `json:"valuesYaml"`
	// BaseConfig is the config of the current release. ValuesYAML wins over it, and the new
	// chart's defaults apply below it, as with --reset-then-reuse-values.
	BaseConfig  map[string]any `json:"baseConfig,omitempty"`
	Release     releaseOptions `json:"release"`
	KubeVersion string         `json:"kubeVersion"`
	APIVersions []string       `json:"apiVersions"`
	// Lookups answers what an earlier response asked for.
	Lookups []lookupAnswer `json:"lookups,omitempty"`
}

type releaseOptions struct {
	Name      string `json:"name"`
	Namespace string `json:"namespace"`
	Revision  int    `json:"revision"`
	IsUpgrade bool   `json:"isUpgrade"`
}

type lookupKey struct {
	APIVersion string `json:"apiVersion"`
	Kind       string `json:"kind"`
	Namespace  string `json:"namespace"`
	// Name is empty for a list.
	Name string `json:"name"`
}

type lookupAnswer struct {
	lookupKey
	// Object is the object or the list. Absent means Kubernetes has none.
	Object map[string]any `json:"object,omitempty"`
}

type renderResponse struct {
	Chart chartFacts `json:"chart"`
	// LookupsNeeded names objects a template asked for and the request did not answer. The rest of
	// the response is then absent.
	LookupsNeeded []lookupKey `json:"lookupsNeeded,omitempty"`
	// StoredChart is the chart in the form of a Helm release record.
	StoredChart *chart.Chart `json:"storedChart,omitempty"`
	// Config is the config of the new release.
	Config map[string]any `json:"config,omitempty"`
	// Manifest is the manifest of the release record, in install order and without hooks and CRDs.
	Manifest string          `json:"manifest"`
	Hooks    []*release.Hook `json:"hooks"`
	CRDs     []crdFile       `json:"crds"`
	Notes    string          `json:"notes,omitempty"`
}

type crdFile struct {
	Path     string `json:"path"`
	Manifest string `json:"manifest"`
}

func render(asked *renderRequest) (*renderResponse, *engineError) {
	loaded, failure := load(asked.Chart)
	if failure != nil {
		return nil, failure
	}
	answer := &renderResponse{Chart: facts(loaded), Hooks: []*release.Hook{}, CRDs: []crdFile{}}
	if err := missingDependencies(loaded); err != nil {
		return nil, fail("dependencies", err)
	}
	if err := chartutil.ValidateReleaseName(asked.Release.Name); err != nil {
		return nil, fail("release", err)
	}
	config, err := loader.LoadValues(strings.NewReader(asked.ValuesYAML))
	if err != nil {
		return nil, fail("values", err)
	}
	if config == nil {
		config = map[string]any{}
	}
	if asked.BaseConfig != nil {
		config = util.CoalesceTables(config, asked.BaseConfig)
	}
	if err := chartutil.ProcessDependencies(loaded, config); err != nil {
		return nil, fail("dependencies", err)
	}
	version, err := common.ParseKubeVersion(asked.KubeVersion)
	if err != nil {
		return nil, fail("kubeVersion", err)
	}
	if want := loaded.Metadata.KubeVersion; want != "" && !chartutil.IsCompatibleRange(want, version.String()) {
		return nil, fail("kubeVersion", fmt.Errorf("the chart requires Kubernetes %s, the cluster runs %s", want, version.Version))
	}
	capabilities := common.DefaultCapabilities.Copy()
	capabilities.KubeVersion = *version
	capabilities.APIVersions = asked.APIVersions
	options := common.ReleaseOptions{
		Name: asked.Release.Name, Namespace: asked.Release.Namespace, Revision: asked.Release.Revision,
		IsUpgrade: asked.Release.IsUpgrade, IsInstall: !asked.Release.IsUpgrade,
	}
	values, err := util.ToRenderValues(loaded, config, options, capabilities)
	if err != nil {
		var invalid util.JSONSchemaValidationError
		if errors.As(err, &invalid) || strings.Contains(err.Error(), "specifications of the schema") {
			return nil, fail("schema", err)
		}
		return nil, fail("values", err)
	}

	lookups := newLookups(asked.Lookups)
	files, err := engine.Engine{CustomTemplateFuncs: template.FuncMap{"lookup": lookups.call}}.Render(loaded, values)
	// A template can fail only because its lookup had no answer yet.
	if len(lookups.needed) > 0 {
		answer.LookupsNeeded = lookups.needed
		return answer, nil
	}
	if err != nil {
		return nil, fail("template", err)
	}
	answer.Notes = takeNotes(files, path.Join(loaded.Name(), "templates", notesFile))
	hooks, manifests, err := releaseutil.SortManifests(files, nil, releaseutil.InstallOrder)
	if err != nil {
		return nil, fail("manifest", err)
	}
	answer.Hooks = append(answer.Hooks, hooks...)
	var manifest strings.Builder
	for _, item := range manifests {
		fmt.Fprintf(&manifest, "---\n# Source: %s\n%s\n", item.Name, item.Content)
	}
	answer.Manifest = manifest.String()
	for _, crd := range loaded.CRDObjects() {
		answer.CRDs = append(answer.CRDs, crdFile{Path: crd.Filename, Manifest: string(crd.File.Data)})
	}
	answer.StoredChart = loaded
	answer.Config = config
	return answer, nil
}

// takeNotes removes every NOTES.txt from files and returns the chart's own.
func takeNotes(files map[string]string, own string) string {
	notes := files[own]
	for name := range files {
		if strings.HasSuffix(name, notesFile) {
			delete(files, name)
		}
	}
	return notes
}

type lookups struct {
	answers map[lookupKey]map[string]any
	seen    map[lookupKey]bool
	needed  []lookupKey
}

func newLookups(answers []lookupAnswer) *lookups {
	known := &lookups{answers: map[lookupKey]map[string]any{}, seen: map[lookupKey]bool{}}
	for _, answer := range answers {
		known.answers[answer.lookupKey] = answer.Object
	}
	return known
}

// call stands in for Helm's lookup. It returns an empty map for a missing object, as Helm does, and
// notes every question that the request did not answer.
func (l *lookups) call(apiVersion, kind, namespace, name string) (map[string]any, error) {
	key := lookupKey{APIVersion: apiVersion, Kind: kind, Namespace: namespace, Name: name}
	object, known := l.answers[key]
	if !known && !l.seen[key] {
		l.seen[key] = true
		l.needed = append(l.needed, key)
	}
	if object == nil {
		return map[string]any{}, nil
	}
	return object, nil
}
