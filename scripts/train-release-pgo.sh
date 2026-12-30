#!/usr/bin/env bash
# Run from the repository root on the native release runner.
set -euo pipefail
target=${1:?expected target triple}
host=${2:?expected server or gpui}
case "$host" in server|gpui) ;; *) exit 2 ;; esac
if [[ "$(rustc -vV | sed -n 's/^host: //p')" != "$target" ]]; then
  echo "PGO training requires a native $target runner" >&2
  exit 1
fi

tools="$(rustc --print sysroot)/lib/rustlib/$target/bin"
out="$PWD/target/release-pgo/$target/$host"
mkdir -p "$out"
raw=$(mktemp -d "$out/raw.XXXXXXXX")
# Git Bash passes these paths in environment variables to native Windows tools.
if [[ "$target" == *-windows-* ]]; then
  tools=$(cygpath -u "$tools")
  out=$(cygpath -m "$out")
  raw=$(cygpath -m "$raw")
fi
# Match the host's release optimizations without adding bench-support to it.
awk '/^\[/{keep = /^\[profile\.release[.\]]/} keep' "rust/$host/Cargo.toml" > "$out/profile.toml"
export CARGO_TARGET_DIR="$out/build"
export RUSTFLAGS="${RUSTFLAGS:-} -Cprofile-generate=$raw"
collect() {
  LLVM_PROFILE_FILE="$raw/$1-%m.profraw" cargo bench --locked --profile release \
    --manifest-path rust/Cargo.toml --config "$out/profile.toml" --target "$target" \
    --features bench-support --bench backend_hot_paths -- \
    --sample-count "$2" --sample-size 2 --color never "$3"
  compgen -G "$raw/$1-*.profraw" >/dev/null
}
train='helm_manifest_parse_250_resources|typed_resource_summaries_10000|json_encode_typed_resource_summaries|pod_list_decode_projected_1000|build_ownership_topology_500_apps::|resource_metrics_decode_and_rollup_10000|rbac_inventory_projection_complete_coverage|argo_list_projection|bounded_log_line_decode_and_drain'
json='scope_cached_rows_owned_encoding|json_encode_resource_scope_rows|json_encode_resource_metrics|json_encode_ownership_topology|json_encode_namespace_summaries|json_encode_dynamic_details|json_encode_selected_resource_events|argo_application_list_json_encoding|rbac_inventory_json_encoding|helm_manifest_summary_json_encoding'
yaml='deployment_yaml_document_prepare_40_containers|secret_yaml_redaction_and_encoding_40_keys|dynamic_document_prepare_40_values|editor_apply_validation_valid|serialize_large_resource_kyaml'
extra='selected_resource_events_500|flux_list_projection|crd_catalog_projection_1000|resource_scope_filter_enrich_dedupe|helm_storage_records_to_latest_releases'
collect original 15 "$train"
collect json 10 "$json"
collect yaml 60 "$yaml"
collect extra 10 "$extra"
"$tools/llvm-profdata" merge -o "$out/backend.profdata" "$raw"/*.profraw
"$tools/llvm-profdata" show "$out/backend.profdata"
