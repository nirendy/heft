// Source-backed scenario, not a runtime trace. A successful agent scan with
// one progress sample; a fast scan may skip progress, a long one repeats it.
import { request, result } from '@githubnext/projections-sdk/extractor'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const entities = {},
    relationships = {}
function actor(id, label, sublabel, type) {
    entities[id] = {
        kind: 'participant',
        label,
        data: { order: Object.keys(entities).length, sublabel, type },
    }
}
actor('app', 'Heft', 'scan session', 'frontend')
actor('ssh', 'SSH client', 'heft-remote', 'security')
actor('agent', 'Agent', 'JSON over stdio', 'backend')
actor('worker', 'Scanner', 'worker thread', 'backend')
actor('disk', 'Disk', 'remote host', 'database')
actor('stats', 'Progress', 'shared counters', 'messagebus')

const app = 'crates/heft-application/src/scan.rs'
const ssh = 'crates/heft-remote/src/ssh.rs'
const agent = 'crates/heft-cli/src/protocol.rs'
const disk = 'crates/heft-scanner/src/disk.rs'
const files = new Map(
    request
        .files()
        .filter((p) => [app, ssh, agent, disk].includes(p))
        .map((p) => [p, readFileSync(join(request.root, p), 'utf8')]),
)
let order = 0
function message(id, from, to, label, variant, phase, source, pattern) {
    order++
    const match = files.get(source)?.match(pattern)
    if (!match) return
    const text = typeof label === 'function' ? label(match) : label
    relationships[id] = {
        kind: 'message',
        from,
        to,
        data: { order, phase, variant, label: text },
        evidence: [
            {
                kind: 'file',
                source,
                location: {
                    line: files.get(source).slice(0, match.index).split('\n')
                        .length,
                },
            },
        ],
    }
}
message(
    'start',
    'app',
    'ssh',
    'scan_disk',
    'emphasis',
    'Request',
    app,
    /client\.scan_disk\(/,
)
message(
    'request',
    'ssh',
    'agent',
    'ScanDisk',
    'security',
    'Request',
    ssh,
    /let req = AgentRequest::ScanDisk/,
)
message(
    'spawn',
    'agent',
    'worker',
    'spawn scan',
    'emphasis',
    'Request',
    agent,
    /scan_disk_streaming\(&expanded/,
)
message(
    'read',
    'worker',
    'disk',
    'read_dir',
    'default',
    'Walk',
    disk,
    /fs::read_dir\(&canonical\)/,
)
message(
    'count',
    'worker',
    'stats',
    'files + bytes',
    'dashed',
    'Walk',
    disk,
    /progress\.bytes\.fetch_add/,
)
message(
    'poll',
    'agent',
    'stats',
    (m) => `poll · ${m[1]} ms`,
    'default',
    'Walk',
    agent,
    /from_millis\(([\d_]+)\)/,
)
message(
    'progress',
    'agent',
    'ssh',
    'ScanProgress · optional tree',
    'dashed',
    'Walk',
    agent,
    /AgentEvent::ScanProgress/,
)
message(
    'notify',
    'ssh',
    'app',
    'on_progress + on_partial',
    'dashed',
    'Walk',
    ssh,
    /on_progress\(\*files/,
)
message(
    'join',
    'worker',
    'agent',
    'join tree',
    'return',
    'Result',
    agent,
    /handle\s*\.join\(\)/,
)
message(
    'complete',
    'agent',
    'ssh',
    (m) =>
        `ScanComplete · ${Number(m[1].replaceAll('_', '')).toLocaleString('en-US')}`,
    'return',
    'Result',
    agent,
    /tree\.compact\(([\d_]+)\);\s*emit\(\s*&mut out,\s*&AgentEvent::ScanComplete/,
)
message(
    'return',
    'ssh',
    'app',
    'DiskTree',
    'return',
    'Result',
    ssh,
    /AgentEvent::ScanComplete .*return Ok/,
)
result({ entities, relationships })
