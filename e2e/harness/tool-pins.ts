import versions from "../kubernetes-versions.json";
const pins = {
	kind: versions.kind.checksums,
	helm: { "darwin-amd64": "34bec4eba761ba5c16d1965ee6b8f5b0abe5993974a802274e2a4f0418893d89", "darwin-arm64": "6b4e61c8cd27d99e5a801e63ff25dd5c70b36875c2cd659d3e9ce6b76fc23198", "linux-amd64": "0403a88ae20913d11b10a2467b50087721fea7581736da6b9d3992f5357fe54b", "linux-arm64": "8cf8f66ecbc252ac8f7f06cca68aba88508ddfde3a6a34feb1678ad1694b4f88", "windows-amd64": "fcfd7b796dcf0f225abc40b5636a3b01f55f3de2fb1dfb18475df94e62c14112" },
} as const;
export const obscuraRelease = "v0.2.5";
export const obscuraArchives = {
	"darwin-amd64": { name: "obscura-x86_64-macos.tar.gz", sha256: "9f354cf929a577491d6ba0ef451e07baefffd19d34115330f69a0e463771d6cd" },
	"darwin-arm64": { name: "obscura-aarch64-macos.tar.gz", sha256: "fcca31eba4280cd67a2e226ef4b015e432d5c089f78cefd074ad12bbc8e23345" },
	"linux-amd64": { name: "obscura-x86_64-linux.tar.gz", sha256: "2116764b99bc084fae3668b68aa535b4cf456e4498845b47493ad4123e83ca36" },
	"linux-arm64": { name: "obscura-aarch64-linux.tar.gz", sha256: "24c549a348b1d464e80aa3f643bc0c874b0a2942fb7836c683528028d0fbb190" },
	"windows-amd64": { name: "obscura-x86_64-windows.zip", sha256: "9e56fa1cc1f9e4fb78926f7e9f36c40166b65177541ad7b7fd9645944c49174e" },
} as const;

export function toolPins(minor: string) {
	// Select the first pinned client within kubectl's one-minor skew limit.
	const client = Object.entries(versions.kubectl).find(([version]) =>
		Math.abs(Number(version.split(".")[1]) - Number(minor.split(".")[1])) <= 1);
	if (!client) throw new Error(`No compatible kubectl for Kubernetes ${minor}`);
	return { ...pins, kubectlRelease: client[0], kubectl: client[1] };
}
