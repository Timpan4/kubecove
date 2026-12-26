package main

import (
	"encoding/json"
	"fmt"

	"k8s.io/apimachinery/pkg/runtime/schema"
	"k8s.io/apimachinery/pkg/util/jsonmergepatch"
	"k8s.io/apimachinery/pkg/util/mergepatch"
	"k8s.io/apimachinery/pkg/util/strategicpatch"
	"k8s.io/client-go/kubernetes/scheme"
)

// patchRequest asks for the patches that Helm's client-side apply sends for a release that was not
// stored with server-side apply.
type patchRequest struct {
	Objects []patchInput `json:"objects"`
}

type patchInput struct {
	// Original comes from the stored manifest, Modified from the new one and Current from the cluster.
	Original json.RawMessage `json:"original"`
	Modified json.RawMessage `json:"modified"`
	Current  json.RawMessage `json:"current"`
}

type patchResponse struct {
	// Patches has one entry for each object, in the same order.
	Patches []patchOutput `json:"patches"`
}

type patchOutput struct {
	// Strategic is false for a JSON merge patch, which Helm uses for custom resources and CRDs.
	Strategic bool            `json:"strategic"`
	Patch     json.RawMessage `json:"patch,omitempty"`
	Error     string          `json:"error,omitempty"`
}

func threeWayPatches(asked *patchRequest) (*patchResponse, *engineError) {
	answer := &patchResponse{Patches: make([]patchOutput, 0, len(asked.Objects))}
	for _, object := range asked.Objects {
		output, err := threeWayPatch(object)
		if err != nil {
			output = patchOutput{Error: err.Error()}
		}
		answer.Patches = append(answer.Patches, output)
	}
	return answer, nil
}

func threeWayPatch(object patchInput) (patchOutput, error) {
	var types struct {
		APIVersion string `json:"apiVersion"`
		Kind       string `json:"kind"`
	}
	if err := json.Unmarshal(object.Modified, &types); err != nil {
		return patchOutput{}, err
	}
	version, err := schema.ParseGroupVersion(types.APIVersion)
	if err != nil {
		return patchOutput{}, err
	}
	// The scheme holds the built-in kinds only, so custom resources and CRDs get a merge patch.
	known, err := scheme.Scheme.New(version.WithKind(types.Kind))
	if err != nil {
		preconditions := []mergepatch.PreconditionFunc{
			mergepatch.RequireKeyUnchanged("apiVersion"),
			mergepatch.RequireKeyUnchanged("kind"),
			mergepatch.RequireMetadataKeyUnchanged("name"),
		}
		patch, err := jsonmergepatch.CreateThreeWayJSONMergePatch(object.Original, object.Modified, object.Current, preconditions...)
		return patchOutput{Patch: patch}, err
	}
	meta, err := strategicpatch.NewPatchMetaFromStruct(known)
	if err != nil {
		return patchOutput{}, fmt.Errorf("no patch rules for %s: %w", types.Kind, err)
	}
	patch, err := strategicpatch.CreateThreeWayMergePatch(object.Original, object.Modified, object.Current, meta, true)
	return patchOutput{Strategic: true, Patch: patch}, err
}
