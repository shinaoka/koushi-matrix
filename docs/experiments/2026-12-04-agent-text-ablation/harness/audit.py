import json, re, sys, os, collections
N = os.path.dirname(os.path.abspath(__file__))
AGENT_TEXT = re.compile(r'(AGENTS\.md|CLAUDE\.md|REPOSITORY_RULES\.md|llms\.txt|CHECKPOINT\.md|docs/(agents|policies|architecture|superpowers|plans|worklogs|qa|reviews)/[^\s"\'`|;)]*|SKILL\.md)')
rows = []
import sys
KEYF = sys.argv[1] if len(sys.argv) > 1 else 'key.tsv'
for line in open(f'{N}/{KEYF}'):
    rid, t, c, r = line.split()
    d = f'{N}/runs/{rid}'; repo = f'{d}/repo'
    opened, mentioned, outside, tools = set(), set(), set(), collections.Counter()
    res = {}
    for l in open(f'{d}/transcript.jsonl'):
        e = json.loads(l)
        if e.get('type') == 'result': res = e
        if e.get('type') != 'assistant': continue
        for blk in e['message']['content']:
            if blk['type'] != 'tool_use': continue
            tools[blk['name']] += 1
            inp = blk['input']; s = json.dumps(inp)
            path = inp.get('file_path') or inp.get('path') or ''
            if blk['name'] == 'Read' and path:
                p = path.replace(repo + '/', '')
                if AGENT_TEXT.search(p): opened.add(p)
            for m in AGENT_TEXT.finditer(s):
                (opened if blk['name'] in ('Read',) else mentioned).add(m.group(0))
            for m in re.finditer(r'/home/[^\s"\'`]+', s):
                if not m.group(0).startswith(repo): outside.add(m.group(0)[:120])
            if re.search(r'(^|[\s;&|])cd \.\.|\.\./\.\.', s): outside.add('relative ../ use')
    u = res.get('usage', {})
    rows.append(dict(id=rid, task=t, cond=c, rep=int(r), cost=res.get('total_cost_usd'), turns=res.get('num_turns'),
                     ms=res.get('duration_ms'), in_tok=u.get('input_tokens',0)+u.get('cache_read_input_tokens',0)+u.get('cache_creation_input_tokens',0),
                     out_tok=u.get('output_tokens'), tools=dict(tools), read_agent_text=sorted(opened),
                     touched_agent_text_in_bash_or_grep=sorted(mentioned - opened), outside=sorted(outside)))
json.dump(rows, open(f'{N}/audit-{KEYF}.json', 'w'), indent=1)
for r in sorted(rows, key=lambda r: (r['task'], r['cond'], r['rep'])):
    print(r['task'], r['cond'], r['rep'], f"${r['cost']:.3f}", r['turns'], f"{r['ms']/1000:.0f}s", r['in_tok'], r['out_tok'], 'READ:', r['read_agent_text'], 'OTHER:', r['touched_agent_text_in_bash_or_grep'], 'OUT:', r['outside'])
