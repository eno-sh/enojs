import {createServer} from "node:http";
import {Hono} from "hono";
import {serve} from "@hono/node-server";
import fs from "node:fs";
const getEnv=(key, fallback="") => (globalThis.Deno ? Deno.env.get(key) : process.env[key]) ?? fallback;
const caseId=getEnv("CASE","S01");
const track=getEnv("TRACK","native");
const port=Number(getEnv("PORT","3000"));
const host="127.0.0.1";
const products=JSON.parse(fs.readFileSync(getEnv("PRODUCTS_FILE","products.json"),"utf8"));
function nativeNodeHandler(req,res){
  const u=new URL(req.url,"http://127.0.0.1");
  if(u.pathname==="/plain"){
    res.statusCode=200; res.setHeader("content-type","text/plain; charset=utf-8"); res.end("Hello, world!"); return;
  }
  if(u.pathname==="/json"){
    const id=u.searchParams.get("id")??"";
    const body=JSON.stringify({id,message:"hello"});
    res.statusCode=200; res.setHeader("content-type","application/json"); res.setHeader("content-length",Buffer.byteLength(body)); res.end(body); return;
  }
  if(u.pathname==="/products"){
    const page=Math.max(1,Number(u.searchParams.get("page")||1));
    const limit=Math.max(1,Math.min(100,Number(u.searchParams.get("limit")||20)));
    const rows=products.slice((page-1)*limit,page*limit);
    const body=JSON.stringify({page,limit,total:products.length,items:rows});
    res.statusCode=200; res.setHeader("content-type","application/json"); res.end(body); return;
  }
  const match=u.pathname.match(/^\/products\/(\d+)$/);
  if(match){ const product=products.find(x=>x.id===Number(match[1])); const body=JSON.stringify(product??null); res.statusCode=product?200:404; res.setHeader("content-type","application/json"); res.end(body); return; }
  if(u.pathname==="/products"&&req.method==="POST"){
    let raw=""; req.setEncoding("utf8"); req.on("data",x=>raw+=x); req.on("end",()=>{try{const p=JSON.parse(raw); if(!Number.isInteger(p.id)||typeof p.name!=="string"||typeof p.price_cents!=="number") throw Error("invalid"); const body=JSON.stringify({ok:true,id:p.id}); res.statusCode=201; res.setHeader("content-type","application/json"); res.end(body);}catch{res.statusCode=400;res.end("bad input");}}); return;
  }
  res.statusCode=404; res.end("not found");
}
function honoApp(){
  const app=new Hono();
  app.get("/plain",c=>c.body("Hello, world!",200,{"content-type":"text/plain; charset=utf-8"}));
  app.get("/json",c=>c.json({id:c.req.query("id")??"",message:"hello"}));
  app.get("/products",c=>{const page=Math.max(1,Number(c.req.query("page")||1));const limit=Math.max(1,Math.min(100,Number(c.req.query("limit")||20)));return c.json({page,limit,total:products.length,items:products.slice((page-1)*limit,page*limit)});});
  app.get("/products/:id",c=>{const p=products.find(x=>x.id===Number(c.req.param("id")));return p?c.json(p):c.json(null,404);});
  app.post("/products",async c=>{try{const p=await c.req.json();if(!Number.isInteger(p.id)||typeof p.name!=="string"||typeof p.price_cents!=="number")return c.text("bad input",400);return c.json({ok:true,id:p.id},201);}catch{return c.text("bad input",400);}});
  return app;
}
const app=track==="portable"?honoApp():null;
if(globalThis.Deno){
  const handler=track==="portable"?app.fetch:async req=>{const u=new URL(req.url);if(u.pathname==="/plain")return new Response("Hello, world!",{headers:{"content-type":"text/plain; charset=utf-8"}});if(u.pathname==="/json")return Response.json({id:u.searchParams.get("id")??"",message:"hello"});return new Response("not found",{status:404});};
  Deno.serve({hostname:host,port,onListen:()=>console.log("READY "+port)},handler);
}else if(globalThis.Bun){
  const handler=track==="portable"?app.fetch:async req=>{const u=new URL(req.url);if(u.pathname==="/plain")return new Response("Hello, world!",{headers:{"content-type":"text/plain; charset=utf-8"}});if(u.pathname==="/json")return Response.json({id:u.searchParams.get("id")??"",message:"hello"});return new Response("not found",{status:404});};
  Bun.serve({hostname:host,port,fetch:handler}); console.log("READY "+port);
}else if(track==="portable"){
  serve({fetch:app.fetch,hostname:host,port},()=>console.log("READY "+port));
}else{
  createServer(nativeNodeHandler).listen(port,host,()=>console.log("READY "+port));
}
