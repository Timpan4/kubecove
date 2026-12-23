import { expect, test } from "bun:test";

import { filterAuditReport } from "../scripts/audit-dependencies";

const extractZipAdvisory = {
	severity: "high",
	title: "Known unpatched advisory",
	url: "https://github.com/advisories/GHSA-jmr9-qjv8-65gv",
};

test("dependency audit ignores only known dev-only transitive advisories", () => {
	const report = filterAuditReport(
		{
			"brace-expansion": [
				{
					severity: "high",
					title: "Known incompatible advisory",
					url: "https://github.com/advisories/GHSA-mh99-v99m-4gvg",
				},
			],
			"extract-zip": [extractZipAdvisory],
			postcss: [
				{
					severity: "high",
					title: "Any other advisory",
					url: "https://github.com/advisories/GHSA-example",
				},
			],
		},
		{},
	);

	expect(report).toEqual({
		postcss: [
			{
				severity: "high",
				title: "Any other advisory",
				url: "https://github.com/advisories/GHSA-example",
			},
		],
	});
});

test("dependency audit restores an ignored production advisory", () => {
	expect(
		filterAuditReport(
			{ "extract-zip": [extractZipAdvisory] },
			{ "extract-zip": [extractZipAdvisory] },
		),
	).toEqual({ "extract-zip": [extractZipAdvisory] });
});

test("dependency audit ignores only the known domutils advisories of the test tooling", () => {
	const advisory = (id: string) => ({ severity: "high", title: id, url: `https://github.com/advisories/${id}` });
	const known = [
		"GHSA-42h4-gpjh-8xhf", "GHSA-67qx-9g9r-35qr", "GHSA-qx47-vpjg-465w",
		"GHSA-f3vc-4w2g-4762", "GHSA-5pwf-qwq7-cwxj", "GHSA-pvqx-4ghw-x6gp",
	].map(advisory);
	const other = advisory("GHSA-example");

	expect(filterAuditReport({ domutils: [...known, other] }, {})).toEqual({ domutils: [other] });
	expect(filterAuditReport({ domutils: known }, { domutils: known })).toEqual({ domutils: known });
	expect(filterAuditReport({ cheerio: known }, {})).toEqual({ cheerio: known });
});
