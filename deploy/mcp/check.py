"""Exercise actual stdio MCP calls against a disposable demo timeline."""
import asyncio
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from urllib.request import Request, urlopen
from urllib.parse import urlparse

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


async def check(url, root):
    def post(path, body, token=""):
        req = Request(url + "api/" + path, json.dumps(body).encode(), {
            "Content-Type": "application/json", "Authorization": "Bearer " + token,
        })
        with urlopen(req, timeout=10) as res:
            if res.status == 200:
                return json.load(res)

    login = post("login", dict(id="alex", secret=Path(sys.argv[1]).read_text().strip()))
    session = login["token"]
    file = root / "grant"

    def issue(scopes):
        grant = post("grants", dict(library="demo", scopes=scopes, ttl=60), session)
        file.write_text(grant["token"])
        return grant

    grant = issue(["search"])
    params = StdioServerParameters(command=sys.executable, args=["-IB", str(Path(__file__).with_name("archive.py"))],
        env={"OMNI_ARCHIVE_PORT": str(urlparse(url).port), "OMNI_GRANT_FILE": str(file)})
    async with stdio_client(params) as streams, ClientSession(*streams) as client:
        await client.initialize()
        assert {t.name for t in (await client.list_tools()).tools} == {"source", "search"}
        query = dict(query="Omni", limit=1)
        assert (await client.call_tool("search", dict(query, limit=11))).isError
        result = await client.call_tool("search", query)
        assert not result.isError and len(result.content) == 1
        item = json.loads(result.content[0].text)
        assert len(item["excerpt"]) <= 400
        citation = {k: item["citation"][k] for k in ("recording", "job")}
        assert (await client.call_tool("source", citation)).isError
        post("grants/" + grant["id"] + "/revoke", {}, session)
        assert (await client.call_tool("search", query)).isError
        grant = issue(["source"])
        result = await client.call_tool("source", citation)
        assert not result.isError and grant["token"] not in str(result) and str(root) not in str(result)
        post("grants/" + grant["id"] + "/revoke", {}, session)
        assert (await client.call_tool("source", citation)).isError
    post("logout", {}, session)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp, subprocess.Popen(
        ["target/debug/omni", "timeline"], stdout=subprocess.PIPE, text=True
    ) as proc:
        try:
            asyncio.run(check(proc.stdout.readline().strip(), Path(tmp)))
        finally:
            proc.terminate()
