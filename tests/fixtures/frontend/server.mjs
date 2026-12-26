import http from "node:http"

const port = Number(process.argv[2])
const backend = process.env.BACKEND_URL

const forwardedHeaders = (request) => {
  const headers = { "x-forwarded-host": request.headers.host }
  if (request.headers["x-laravel-lane"]) {
    headers["x-laravel-lane"] = request.headers["x-laravel-lane"]
  }
  return headers
}

const page = (count) => `<!DOCTYPE html>
<html>
  <body>
    <h1 id="count">Users: ${count}</h1>
    <button id="add">Add user</button>
    <p id="status"></p>
    <script>
      document.getElementById("add").addEventListener("click", async () => {
        const signUp = await fetch("/api/sign-up", { method: "POST" })
        document.getElementById("status").textContent = await signUp.text()
        const count = await fetch("/api/users/count")
        document.getElementById("count").textContent = "Users: " + (await count.text())
      })
    </script>
  </body>
</html>`

const proxy = async (request, response) => {
  const chunks = []
  for await (const chunk of request) chunks.push(chunk)
  const upstream = await fetch(backend + request.url, {
    method: request.method,
    headers: forwardedHeaders(request),
    body: chunks.length ? Buffer.concat(chunks) : undefined
  })
  response.writeHead(upstream.status, { "content-type": upstream.headers.get("content-type") ?? "text/plain" })
  response.end(await upstream.text())
}

http
  .createServer(async (request, response) => {
    try {
      if (request.url === "/health") {
        response.end("ok")
      } else if (request.url === "/lane") {
        response.end(request.headers["x-laravel-lane"] ?? "missing")
      } else if (request.url === "/coverage") {
        response.writeHead(200, { "content-type": "text/html" })
        response.end(`<!DOCTYPE html><html><body><p id="covered"></p><script src="/app.js"></script></body></html>`)
      } else if (request.url === "/app.js") {
        response.writeHead(200, { "content-type": "text/javascript" })
        response.end(`function covered() { document.getElementById("covered").textContent = "Covered" }\ncovered(); //# sourceMappingURL=app.js.map\n`)
      } else if (request.url === "/app.js.map") {
        response.writeHead(200, { "content-type": "application/json" })
        response.end(JSON.stringify({ version: 3, sources: ["src/app.ts"], names: [], mappings: "AAAA" }))
      } else if (request.url.startsWith("/api/")) {
        await proxy(request, response)
      } else if (request.url === "/users") {
        const count = await fetch(backend + "/api/users/count", { headers: forwardedHeaders(request) })
        response.writeHead(200, { "content-type": "text/html" })
        response.end(page(await count.text()))
      } else {
        response.writeHead(404)
        response.end("not found")
      }
    } catch (error) {
      response.writeHead(500)
      response.end(String(error))
    }
  })
  .listen(port, "127.0.0.1")
