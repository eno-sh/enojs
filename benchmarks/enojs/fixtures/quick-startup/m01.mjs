console.log("READY_M01");
const handle = setInterval(() => {}, 1000);
setTimeout(() => { clearInterval(handle); console.log("M01_DONE"); }, 30000);
