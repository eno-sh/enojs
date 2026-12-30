/** @jsxRuntime classic */
/** @jsx h */
const h = (tag: any, props: any, ...children: any[]) => ({ tag, props: props || {}, children });
const el = <div id="x">hello {40 + 2}</div>;
console.log("TSX_OK", JSON.stringify(el));
