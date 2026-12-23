// Fails if a Windows executable opens a console window or needs the Visual C++ runtime,
// which the installer does not carry. Usage: node scripts/check-windows-exe.mjs <exe>
import { readFileSync } from "node:fs";

const path = process.argv[2];
if (!path) throw new Error("Usage: check-windows-exe.mjs <exe>");
const file = readFileSync(path);
const header = file.readUInt32LE(0x3c);
if (file.toString("latin1", header, header + 4) !== "PE\0\0") throw new Error(`${path} is not a Windows executable`);
const optional = header + 24;
if (file.readUInt16LE(optional) !== 0x20b) throw new Error(`${path} is not a 64-bit executable`);

const sections = Array.from({ length: file.readUInt16LE(header + 6) }, (_, index) => {
	const entry = optional + file.readUInt16LE(header + 20) + index * 40;
	return { address: file.readUInt32LE(entry + 12), size: file.readUInt32LE(entry + 16), offset: file.readUInt32LE(entry + 20) };
});
const fileOffset = (address) => {
	const section = sections.find((each) => address >= each.address && address < each.address + each.size);
	if (!section) throw new Error(`No section holds address ${address}`);
	return address - section.address + section.offset;
};
// Each import table entry has 20 bytes and holds the address of its DLL name at byte 12.
const imports = [];
for (let entry = fileOffset(file.readUInt32LE(optional + 120)); file.readUInt32LE(entry + 12) !== 0; entry += 20) {
	const name = fileOffset(file.readUInt32LE(entry + 12));
	imports.push(file.toString("latin1", name, file.indexOf(0, name)));
}

const problems = [];
const subsystem = file.readUInt16LE(optional + 68);
if (subsystem !== 2) problems.push(`it has subsystem ${subsystem}, not 2 (windows), so it opens a console window`);
const runtime = imports.filter((name) => /^(vcruntime|msvcp|concrt)\d/i.test(name));
if (runtime.length > 0) problems.push(`it needs ${runtime.join(", ")}`);
if (problems.length > 0) {
	console.error(`${path}: ${problems.join("; ")}`);
	process.exit(1);
}
console.log(`${path}: windows subsystem, ${imports.length} imported DLLs, no Visual C++ runtime`);
