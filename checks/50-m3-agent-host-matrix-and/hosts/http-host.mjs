// The MCP TypeScript SDK 1.32.2's Client over Streamable HTTP, as an MCP client of an older
// version speaks to /mcp with a token it has. Gate 21's older.sh runs it.
//
//   node http-host.mjs URL TOKEN     (NODE_EXTRA_CA_CERTS names the server's certificate)
//
// It connects, prints {protocol, server, session, tools}, then takes one call a line on stdin,
// {tool, args}, and prints its result, {is_error, text, sc, members}, `members` being the names of
// the result's members, or {error}. It asks for structuredContent, but not for a line with
// `plain: true`. It ends with stdin.
import { createInterface } from 'node:readline';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js';

const [url, token] = process.argv.slice(2);
const emit = (obj) => process.stdout.write(`${JSON.stringify(obj)}\n`);
const transport = new StreamableHTTPClientTransport(new URL(url), {
  requestInit: { headers: { Authorization: `Bearer ${token}` } },
});
const client = new Client({ name: 'older', version: '1.32.2' }, { capabilities: { elicitation: { form: {}, url: {} } } });
await client.connect(transport);
const { tools } = await client.listTools();
emit({
  protocol: transport.protocolVersion,
  server: client.getServerVersion().name,
  session: transport.sessionId ?? null,
  tools: tools.map((t) => t.name),
});
for await (const line of createInterface({ input: process.stdin })) {
  const { tool, args, plain } = JSON.parse(line);
  try {
    // With progress asked for, the answer comes as a stream.
    const r = await client.callTool({ name: tool, arguments: args, ...(plain ? {} : { _meta: { 'salsa/structuredContent': true } }) }, undefined, { onprogress: () => {} });
    emit({
      is_error: r.isError ?? false,
      text: r.content.map((c) => c.text ?? '').join('\n'),
      sc: r.structuredContent ?? null,
      members: Object.keys(r),
    });
  } catch (e) {
    emit({ error: `${e.code ?? ''} ${e.message}` });
  }
}
await client.close();
