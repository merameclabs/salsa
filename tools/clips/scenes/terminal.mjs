// An SSH terminal in a tab: opened from home, a couple of commands, vim full-screen on a file,
// and the terminal reflowing when the panel beside it opens and closes.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const APP = `from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os

PORT = int(os.environ.get("PORT", "8080"))
ITEMS = {"espresso": 3.20, "flat white": 4.10, "croissant": 2.80}


class Shop(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/healthz":
            return self.reply(200, {"ok": True})
        if self.path == "/items":
            return self.reply(200, ITEMS)
        self.reply(404, {"error": "no such page"})

    def reply(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(data)


if __name__ == "__main__":
    print(f"shop-api listening on :{PORT}")
    HTTPServer(("", PORT), Shop).serve_forever()
`;

/** The host's own files: a small project in the shell's home, with a history. */
export function project(home) {
  const dir = path.join(home, 'shop-api');
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(path.join(dir, 'deploy'), { recursive: true });
  fs.mkdirSync(path.join(dir, 'tests'));
  const git = (...args) => execFileSync('git', ['-c', 'user.name=Sam Rivera', '-c', 'user.email=sam@example.com', '-c', 'init.defaultBranch=main', ...args],
    { cwd: dir, env: { PATH: process.env.PATH, HOME: home, GIT_CONFIG_NOSYSTEM: '1' } });
  const commit = (msg, files) => {
    for (const [name, text, mode] of files) fs.writeFileSync(path.join(dir, name), text, { mode: mode ?? 0o644 });
    git('add', '-A');
    git('commit', '-q', '-m', msg);
  };
  git('init', '-q');
  commit('Start the shop API', [['README.md', '# shop-api\n\nThe shop\'s price list, over HTTP.\n'], ['app.py', APP.replace(', "croissant": 2.80', '').replace(/        if self.path == "\/healthz":\n.*\n/, '')]]);
  commit('Add a health check', [['app.py', APP.replace(', "croissant": 2.80', '')]]);
  commit('Deploy with one script', [['deploy/run.sh', '#!/bin/sh\nexec python3 app.py\n', 0o755], ['Makefile', 'run:\n\t./deploy/run.sh\n']]);
  commit('Test the price list', [['tests/test_items.py', 'from app import ITEMS\n\n\ndef test_prices():\n    assert all(p > 0 for p in ITEMS.values())\n']]);
  commit('Sell croissants', [['app.py', APP]]);
  fs.writeFileSync(path.join(home, '.vimrc'), 'syntax on\nset number ruler laststatus=2 nowrap hlsearch incsearch\nset viminfo=\n');
}

export const viewport = { width: 1024, height: 576 };

export default async function (clip) {
  const { page } = clip;
  project(clip.stage.home);
  // The escape chord's tip shows on a person's first session only: this isn't their first.
  await page.evaluate(() => localStorage.setItem('salsa.hint.chord', '1'));
  await page.goto(`${clip.url}/app`);
  const card = page.getByRole('link', { name: 'web-01' }).first();
  await card.waitFor();
  await page.evaluate(() => document.activeElement?.blur());
  await clip.move({ x: 600, y: 280 }, { ms: 1 });
  await clip.pause(600);

  await clip.start();
  await clip.pause(400);
  await clip.click(card);
  await page.getByTestId('app-session-status').filter({ hasText: 'Open' }).first().waitFor({ timeout: 30000 });
  await clip.pause(500);
  await clip.type('cd shop-api && ls --color');
  await clip.press('Enter', { after: 700 });
  await clip.type('git log --oneline');
  await clip.press('Enter', { after: 1100 });
  await clip.type('vim app.py');
  await clip.press('Enter', { after: 1300 });
  await clip.type('/ITEMS', { delay: 130 });
  await clip.press('Enter', { after: 700 });
  // The terminal's room changes: the program is told, and draws itself again.
  await clip.click('[data-testid=app-nav-toggle]', { after: 1500 });
  await clip.click('[data-testid=app-nav-toggle]', { after: 1200 });
  await clip.stop();
  await page.keyboard.type(':q!\n');
}
