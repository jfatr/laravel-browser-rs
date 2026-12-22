// The frontend of server.mjs, slow to start answering and to stop.
console.log(`started ${process.pid}`)
process.on("SIGTERM", () => {
  console.log("stopping")
  setTimeout(() => process.exit(), 2000)
})
await new Promise((resolve) => setTimeout(resolve, 1000))
await import("./server.mjs")
