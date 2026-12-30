import { mkdtempSync, rmSync, symlinkSync, writeFileSync, promises } from "node:fs";
import { readlink } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

function check(condition, message) {
  if (!condition) throw new Error(message);
}

const directory = mkdtempSync(join(tmpdir(), "eno-readlink-"));
const target = join(directory, "target.txt");
const link = join(directory, "link");
try {
  writeFileSync(target, "data");
  symlinkSync("target.txt", link);

  check(await promises.readlink(link) === "target.txt", "default readlink value");
  check(await readlink(link, "hex") === "7461726765742e747874", "hex readlink value");
  const bytes = await readlink(link, { encoding: "buffer" });
  check(Buffer.isBuffer(bytes) && bytes.toString() === "target.txt", "buffer readlink value");

  let missingCode;
  try {
    await readlink(join(directory, "missing"));
  } catch (error) {
    missingCode = error.code;
  }
  check(missingCode === "ENOENT", "missing readlink target did not reject with ENOENT");

  let nonLinkCode;
  try {
    await readlink(target);
  } catch (error) {
    nonLinkCode = error.code;
  }
  check(nonLinkCode === "EINVAL", "readlink on a regular file did not reject with EINVAL");
  console.log("fs.promises.readlink checks passed");
} finally {
  rmSync(directory, { recursive: true, force: true });
}
