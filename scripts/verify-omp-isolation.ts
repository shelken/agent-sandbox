import assert from "node:assert/strict";
import { Database } from "bun:sqlite";
import { execFileSync } from "node:child_process";
import { basename, dirname, join } from "node:path";
import { homedir } from "node:os";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";

const sb = process.argv[2] ?? "./result/bin/sb-default";
const agent = join(homedir(), ".omp/agent");
const dir = mkdtempSync(join(agent, ".isolation-"));
const tag = basename(dir);
const session = join(agent, "sessions", tag);
const db = new Database(join(dir, "probe.db"));
try {
  db.run("PRAGMA journal_mode=WAL; CREATE TABLE probe(value TEXT); INSERT INTO probe VALUES('host')");
  mkdirSync(session, {recursive:true});
  writeFileSync(join(session, "owner"), "host");
  const guest = `
    import assert from 'node:assert/strict';
    import { Database } from 'bun:sqlite';
    import { execFileSync } from 'node:child_process';
    import { existsSync, mkdirSync, openSync, closeSync, rmSync, writeFileSync } from 'node:fs';
    const dir = '/root/.omp/agent/' + process.argv[1];
    const session = '/root/.omp/agent/sessions/' + process.argv[1];
    assert.equal(existsSync(dir), false, 'host database directory is visible in guest');
    assert.equal(existsSync(session), false, 'host session directory is visible in guest');
    assert.equal(execFileSync('findmnt', ['-n', '-o', 'FSTYPE', '-T', '/root/.omp/agent'], {encoding:'utf8'}).trim(), 'ext4');
    assert.throws(() => {
      const probe = '/root/.agents/' + process.argv[1];
      try { writeFileSync(probe, 'probe'); } finally { rmSync(probe, {force:true}); }
    }, {code:'EROFS'});
    assert.throws(() => { const fd = openSync('/root/.omp/agent/config.yml', 'r+'); closeSync(fd); }, {code:'EROFS'});
    let db;
    try {
      mkdirSync(dir);
      mkdirSync(session, {recursive:true});
      db = new Database(dir + '/probe.db');
      writeFileSync(session + '/owner', 'guest');
      db.run("PRAGMA journal_mode=WAL; CREATE TABLE probe(value TEXT); INSERT INTO probe VALUES('guest')");
      const peer = new Database(dir + '/probe.db');
      assert.equal(peer.query('SELECT value FROM probe').get().value, 'guest');
      peer.close();
      db.run("INSERT INTO probe VALUES('guest-after-peer')");
      assert.equal(db.query('SELECT count(*) AS n FROM probe').get().n, 2);
    } finally {
      db?.close();
      rmSync(dir, {recursive:true, force:true});
      rmSync(session, {recursive:true, force:true});
    }
  `;
  execFileSync(sb, ["exec", "bun", "-e", guest, tag], { stdio: "pipe", timeout: 30_000 });
  assert.equal(readFileSync(join(session, "owner"), "utf8"), "host");
  assert.equal(db.query("SELECT value FROM probe").get().value, "host");
  db.run("INSERT INTO probe VALUES('host-after-guest')");
  assert.equal(db.query("SELECT count(*) AS n FROM probe").get().n, 2);
  const proof = { timestamp: new Date().toISOString(), checks: ["guest ext4", "separate databases and WAL", "separate sessions", "read-only config", "read-only skills"] };
  const output = "artifacts/verify/omp-isolation.json";
  mkdirSync(dirname(output), {recursive:true});
  writeFileSync(output, JSON.stringify(proof, null, 2) + "\n");
  console.log(JSON.stringify(proof));
} finally {
  db.close();
  rmSync(dir, {recursive:true});
  rmSync(session, {recursive:true, force:true});
}
