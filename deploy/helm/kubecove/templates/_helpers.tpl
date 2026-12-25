{{- define "kubecove.name" -}}
{{- if contains "kubecove" .Release.Name }}{{ .Release.Name | trunc 50 | trimSuffix "-" }}{{ else }}{{ printf "%s-kubecove" .Release.Name | trunc 50 | trimSuffix "-" }}{{ end }}
{{- end }}

{{- /* Cluster-scoped names include the namespace, so two installations cannot share a role. */}}
{{- define "kubecove.clusterName" -}}
{{- printf "%s-%s" .Release.Namespace (include "kubecove.name" .) }}
{{- end }}

{{- define "kubecove.selector" -}}
app.kubernetes.io/name: kubecove
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{- define "kubecove.labels" -}}
{{ include "kubecove.selector" . }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ .Chart.Name }}-{{ .Chart.Version }}
{{- end }}

{{- define "kubecove.perUser" -}}
{{- if ne .Values.kubernetesAccess.mode "shared" }}true{{ end }}
{{- end }}

{{- /* Whether this release runs a server that keeps users, and not only a registered cluster's account. */}}
{{- define "kubecove.keepsUsers" -}}
{{- if and (include "kubecove.perUser" .) (not .Values.remoteCluster) }}true{{ end }}
{{- end }}

{{- /* Setting either list restricts both. */}}
{{- define "kubecove.allowlisted" -}}
{{- if or .Values.impersonation.allowedGroups .Values.impersonation.allowedUsers }}true{{ end }}
{{- end }}

{{- define "kubecove.allowedUsers" -}}
{{- concat (list "kubecove:user") .Values.impersonation.allowedUsers | uniq | toYaml }}
{{- end }}

{{- /*
Core resources that read-only mode shows. RBAC has no deny rules, so secrets, pods/exec,
pods/attach, pods/portforward and every proxy subresource must stay off this list.
*/}}
{{- define "kubecove.coreReadResources" -}}
- componentstatuses
- configmaps
- endpoints
- events
- limitranges
- namespaces
- nodes
- persistentvolumeclaims
- persistentvolumes
- pods
- pods/log
- pods/status
- podtemplates
- replicationcontrollers
- replicationcontrollers/scale
- resourcequotas
- serviceaccounts
- services
{{- end }}

{{- define "kubecove.coreWriteResources" -}}
- configmaps
- endpoints
- events
- limitranges
- persistentvolumeclaims
- pods
- pods/eviction
- podtemplates
- replicationcontrollers
- replicationcontrollers/scale
- resourcequotas
- serviceaccounts
- services
{{- end }}

{{- /* Never "*" here: it would include the core group, and with it Secrets and exec. */}}
{{- define "kubecove.apiGroups" -}}
- admissionregistration.k8s.io
- apiextensions.k8s.io
- apiregistration.k8s.io
- apps
- argoproj.io
- autoscaling
- batch
- cert-manager.io
- certificates.k8s.io
- cilium.io
- coordination.k8s.io
- discovery.k8s.io
- events.k8s.io
- flowcontrol.apiserver.k8s.io
- gateway.networking.k8s.io
- helm.toolkit.fluxcd.io
- image.toolkit.fluxcd.io
- keda.sh
- kustomize.toolkit.fluxcd.io
- metrics.k8s.io
- networking.k8s.io
- node.k8s.io
- notification.toolkit.fluxcd.io
- policy
- rbac.authorization.k8s.io
- resource.k8s.io
- scheduling.k8s.io
- snapshot.storage.k8s.io
- source.extensions.fluxcd.io
- source.toolkit.fluxcd.io
- storage.k8s.io
{{- range .Values.capabilities.extraReadApiGroups }}
- {{ . | quote }}
{{- end }}
{{- end }}
