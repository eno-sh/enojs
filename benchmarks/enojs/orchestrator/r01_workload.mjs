import { performance } from "node:perf_hooks";
import crypto from "node:crypto";
import { chunk, uniq } from "lodash-es";
import { z } from "zod";
import { Hono } from "hono";
import yaml from "js-yaml";
import ms from "ms";
import pako from "pako";
import { sprintf } from "sprintf-js";
import stripAnsi from "strip-ansi";
import mime from "mime-types";
import camelcase from "camelcase";
import decamelize from "decamelize";
import minimatch from "minimatch";
import expand from "brace-expansion";
import cookie from "cookie";
import Negotiator from "negotiator";
import accepts from "accepts";
import yargsParser from "yargs-parser";
import sourceMap from "source-map";
import pLimit from "p-limit";
import colorConvert from "color-convert";

const t0 = performance.now();

const schema = z.object({ id: z.number().int(), tags: z.array(z.string()) });
const parsedZod = schema.parse({ id: 7, tags: ["a", "b", "a"] });
const uniqTags = uniq(parsedZod.tags);
const chunks = chunk([1, 2, 3, 4, 5], 2);

const app = new Hono();
app.get("/ping", (c) => c.text("pong"));

const yamlOut = yaml.dump({ ok: true, count: chunks.length });
const yamlIn = yaml.load(yamlOut);

const msVal = ms("2h");
const compressed = pako.deflate(new TextEncoder().encode("enojs-r01-payload-repeat-repeat"));
const restored = new TextDecoder().decode(pako.inflate(compressed));

const formatted = sprintf("%s:%04d", "item", 42);
const plainAnsi = stripAnsi("\u001b[31mred\u001b[39m");
const contentType = mime.lookup("json");
const camel = camelcase("hello-world-case");
const decamel = decamelize("helloWorldCase");
const matched = minimatch("src/app.ts", "**/*.ts");
const expanded = expand("a{1,2}b");
const parsedCookie = cookie.parse(cookie.serialize("sid", "xyz123"));

const reqLike = { headers: { accept: "application/json, text/plain;q=0.8", "accept-encoding": "gzip, br" } };
const negMedia = new Negotiator(reqLike).mediaTypes();
const accType = accepts(reqLike).type(["text/plain", "application/json"]);
const parsedArgs = yargsParser(["--port", "8080", "--mode=fast"]);

const sm = new sourceMap.SourceMapGenerator({ file: "out.js" });
sm.addMapping({ generated: { line: 1, column: 0 }, source: "in.ts", original: { line: 1, column: 0 } });
const smJson = sm.toString();

const limit = pLimit(2);
const limitedRes = await Promise.all([limit(() => 10), limit(() => 20)]);
const hexColor = colorConvert.rgb.hex(16, 32, 48);

const summary = {
  pkg_count: 20,
  uniqTags,
  chunks,
  hasHono: typeof app.fetch === "function",
  yamlIn,
  msVal,
  restored,
  formatted,
  plainAnsi,
  contentType,
  camel,
  decamel,
  matched,
  expanded,
  parsedCookie,
  negMedia,
  accType,
  parsedArgsPort: parsedArgs.port,
  smLen: smJson.length,
  limitedRes,
  hexColor,
};

const digest = crypto.createHash("sha256").update(JSON.stringify(summary)).digest("hex");
const elapsedSeconds = (performance.now() - t0) / 1000;

const valid =
  summary.pkg_count === 20 &&
  summary.hasHono &&
  summary.msVal === 7200000 &&
  summary.restored === "enojs-r01-payload-repeat-repeat" &&
  summary.formatted === "item:0042" &&
  summary.plainAnsi === "red" &&
  summary.contentType === "application/json" &&
  summary.camel === "helloWorldCase" &&
  summary.decamel === "hello_world_case" &&
  summary.matched === true &&
  summary.expanded.join(",") === "a1b,a2b" &&
  summary.parsedCookie.sid === "xyz123" &&
  summary.accType === "application/json" &&
  summary.parsedArgsPort === 8080 &&
  summary.limitedRes[0] + summary.limitedRes[1] === 30 &&
  summary.hexColor === "102030";

console.log(
  "RESULT " +
    JSON.stringify({
      case: "R01",
      elapsed_seconds: elapsedSeconds,
      operations: 20,
      primary_value: elapsedSeconds * 1000,
      digest,
      valid,
    })
);
