import { gitSeedIdentity } from "./git-seed";

export type GitEdit = {
	branch: string;
	message: string;
	/** File contents by path. `null` deletes the file. */
	files: Record<string, string | null>;
};

const quoted = (value: string) => `'${value.replaceAll("'", "'\\''")}'`;

/**
 * Commits to the disposable repository from the Git server's editor container and prints the new commit.
 * Each spec uses its own branch, so one spec's commit never moves another one's revision.
 */
export function commitScript({ branch, message, files }: GitEdit, repository = "/srv/git/fixtures.git", work = "/tmp/kubecove-lab-edit") {
	if (!/^lab-[a-z0-9-]+$/.test(branch)) throw new Error("lab commits go to a lab- branch");
	const edits = Object.entries(files).map(([path, content]) => {
		if (!/^[a-zA-Z0-9_-][a-zA-Z0-9._-]*(?:\/[a-zA-Z0-9_-][a-zA-Z0-9._-]*)*$/.test(path)) throw new Error(`unsafe repository path ${path}`);
		if (content === null) return `rm -f ${quoted(path)}`;
		const directory = path.includes("/") ? `mkdir -p ${quoted(path.slice(0, path.lastIndexOf("/")))}\n` : "";
		return `${directory}printf %s ${quoted(Buffer.from(content).toString("base64"))} | base64 -d > ${quoted(path)}`;
	});
	return [
		"set -eu",
		`rm -rf ${quoted(work)}`,
		`git clone --quiet --no-checkout ${quoted(repository)} ${quoted(work)}`,
		`cd ${quoted(work)}`,
		`git config user.name ${quoted(gitSeedIdentity.name)}`,
		`git config user.email ${quoted(gitSeedIdentity.email)}`,
		`if git show-ref --verify --quiet refs/remotes/origin/${branch}; then git checkout --quiet -B ${branch} origin/${branch}; else git checkout --quiet --orphan ${branch}; git read-tree --empty; fi`,
		...edits,
		"git add --all",
		`git commit --quiet --no-gpg-sign --allow-empty -m ${quoted(message)}`,
		`git push --quiet origin ${branch}`,
		"git rev-parse HEAD",
	].join("\n");
}
