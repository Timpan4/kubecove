# ADR 0047: Offline manifest projects and Kustomize rendering

## Status

Accepted on 2026-12-24 under the owner's delegation for roadmap Waves 2 and 3.

It builds on the reviewed Plan of ADR 0045. Refusing this record leaves that engine without local manifests as an input and changes nothing else.

## Context

[ADR 0006](0006-guarded-selected-resource-yaml-apply.md) lets a user edit one live object. A developer usually starts from files: a folder of manifests, a Kustomize overlay, or a chart with several values files. Today they have to leave KubeCove to see what such a project renders, which file to change and what a cluster would say about it.

Reading files and rendering overlays cross boundaries that KubeCove has not crossed before. `kustomize build` can run plugins, call Helm and fetch remote bases, and a file reader can leave the folder it was pointed at.

## Decision

### File access

- The user picks the input. A browser sends the bytes of the selected files. The desktop app opens the native dialog for a folder or for single files. It reads only below that folder, or only those files.
- In a folder, the desktop reader never follows a link, checks that each file still resolves inside the folder, skips hidden folders and reads only configuration text files. It names what it skipped. Single files have the same size limits, and a file that is not UTF-8 text or repeats a name is skipped and named.
- The desktop app can read the same selection again without a dialog: when the user presses `Reload files`, and before each review. It uses the same reader and limits and cannot reach another selection. It does not watch files or read them in the background. A selection that cannot be read again stops the review. Files that changed are named and previewed before a review can open. An unsaved edit in KubeCove is kept.
- The picked paths stay in the memory of the desktop process while the project is open. They are not stored or logged, and no request contains them. Each read resolves the picked path again. When it leads to another place than when it was picked, such as a folder that was replaced by a link, the read is refused. The message names the picked path and the reason, and asks the user to pick again. A browser cannot read a selection again.
- There is no command that takes a path. The server cannot read files on its host, and a remote desktop client reads locally and sends the bytes.
- Paths are relative and normalized. A path that is absolute, has a drive or climbs with `..` refuses the input.
- The backend holds files for one request. The client keeps them in memory while the project is open. They are not stored or logged.

### Limits

| Limit | Value |
| --- | --- |
| Files | 400 |
| One file | 512 KiB |
| All files | 1.5 MiB, below the server's 2 MiB request limit |
| Rendered objects | 2,000 |
| Objects in one Plan | 200 |

YAML aliases can make a small file expand to gigabytes. KubeCove counts the values and their text with every alias expanded, before it stores any of them. All files of a project share one limit of about 64 MiB, and each Kustomize render has another. A file over the limit is an error, and so is every file after it. An entry with such a file cannot be applied.

At most four projects are parsed or rendered at the same time on one server.

A limit on the number or total size of files refuses the project, because a project with missing files renders something else. A single large file is skipped and named.

### Renderer

KubeCove has its own bounded Kustomize renderer in Rust. It works on the files in memory and has no access to the file system, the network or processes. It supports a listed set of features. Everything else is an error with the file and line:

- plugins, `exec` and container functions
- remote resources, bases and components
- Helm chart inflation
- a path that leaves the project, and a kustomization that includes itself

An error means that objects can be missing. The result says so, and no Plan can be confirmed from it.

Running the `kustomize` binary was considered. It supports every feature, but KubeCove would have to ship and update another tool for each platform, and prevent plugins and remote fetches through flags and a sandbox that do not exist on all three platforms.

Chart templates are not rendered here. Values files can be compared.

### What an offline preview claims

An offline result shows what the files say. It never says that a cluster accepts, admits or runs an object.

- The schema check uses the kubeconform lint that YAML apply already has. It can download a schema that is not cached, so it runs only when the user asks for it. A missing schema or checker is shown as such and never as valid.
- The comparison with the cluster keeps three parts apart: the local object, the API server's dry run and the live object. A part that was denied, refused, missing or not read shows that reason in its own place.
- The dry run follows the field manager rule of [ADR 0045](0045-multi-object-plans.md). It is repeated with force only when it conflicts with fields that KubeCove set when it created the object, and when every other manager keeps its fields. It stays a dry run.
- A successful dry run describes that moment. Applying goes through a Plan, which reviews every object again.

### Owner of a live object

KubeCove reads only the metadata of the live object and names the source to edit: a standalone manifest, a Helm value, a Kustomize overlay, or an Argo CD or Flux source. With competing evidence it shows every candidate, chooses none and keeps the draft. A Helm chart that Argo CD renders is an Argo CD source, not a Helm release.

A file of the open project is a match by path and identity. KubeCove does not compare the open project with a repository and says so. A path is weak evidence: when several sources name the same path, or the sources in the project name different repositories, KubeCove shows the competing owners and picks none.

A match can be incomplete, and the result then says so. It names each entry that rendered with errors. It also says when a file names no namespace, because the file may then be meant for an object in another one. An object with the same namespace comes first.

All overlays of one lookup share one render limit. The result says how many were not checked. The lookup stops between two entries when the request is cancelled or the session ends.

### Secrets

Secret values are replaced before a rendered object leaves Rust. The Kustomize renderer withholds them itself and marks the object with a `secretWithheld` warning. A pair with a withheld value on either side is shown as not compared, with the reason and never as unchanged. Only its known differences, such as an added key, are listed. When both values are known, a comparison reports that one changed, not what it was. Helm values with a sensitive name or a credential in their text are withheld in the same way. Secrets and objects with a withheld value are not compared with the cluster. A Plan lists Secrets as excluded and applies the other objects.

### Order in a Plan

Namespaces come first. An object in a namespace that the same Plan creates is marked as partly previewed, and the Plan engine checks it right before it is created.

A Plan writes only the kinds that [ADR 0045](0045-multi-object-plans.md#manifests) lists. RBAC objects, admission configuration, custom resource definitions and custom resources are Blocked by group and kind before KubeCove asks the cluster about them, which stops the whole Plan. The project can still be opened, rendered and compared. A user who needs such an object applies it in another way, and reviews an entry that leaves it out.

A Plan can create a Namespace but not change it. An existing Namespace is Unchanged or, when the file edits it, Excluded with a reason that says that the edits are not applied. Neither stops the Plan, so a project that holds its own Namespace can be reviewed again.

## Consequences

- The supported Kustomize features have to be kept in line with upstream. A project that uses others needs its own tools.
- The heuristics for sensitive Helm values can hide a harmless value or miss an unusual name. The user already has the file, so the risk is in screenshots and shared sessions.
- Files that one user opens on a shared server stay in that request. The schema cache is shared, as it is for the existing lint.

## Separate choices

1. The file access, limits and own renderer stay as described. They keep the boundary small and the same on all platforms.
2. A Plan excludes Secrets and says so. Blocking the whole Plan makes most real overlays unusable.
3. A Plan does not write custom resource definitions or custom resources. A definition changes the API of the whole cluster, and ADR 0045 keeps such kinds out of manifest Plans.
