const child = require("./require_main_child.cjs");
if (require.main !== module) throw new Error("entry require.main should be module");
if (child.requireMain !== module) throw new Error("child require.main should reference entry module");
if (child.module === module) throw new Error("child module should be distinct from entry module");
console.log("require.main checks passed");
