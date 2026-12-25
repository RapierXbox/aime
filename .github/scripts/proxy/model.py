# a language model for check-proxy.sh, in the chat completions format: one word, a break, another word
import json
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Model(BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.send({"choices": [{"delta": {"content": "one"}}]})
        time.sleep(4)
        self.send({"choices": [{"delta": {"content": "two"}, "finish_reason": "stop"}]})
        self.send({"choices": [], "usage": {"prompt_tokens": 1, "completion_tokens": 2}})

    def send(self, chunk):
        self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())


ThreadingHTTPServer(("", 8080), Model).serve_forever()
