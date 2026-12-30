process.stdout.write("fork-child-ready\n");

process.on("message", (message) => {
  if (message.mode === "advanced") {
    process.send({
      mode: message.mode,
      arg: process.argv[2],
      map: message.map,
      bytes: message.bytes,
      cycle: message.cycle,
    });
  } else {
    process.send({ mode: message.mode, arg: process.argv[2], value: message.value });
  }
});
