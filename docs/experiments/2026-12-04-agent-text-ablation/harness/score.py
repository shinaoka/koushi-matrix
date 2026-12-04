# Scorecard + pre-registered prune rule. Reads grades/, judge/, audit*.json.
import json, os, statistics as st, sys
N = os.path.dirname(os.path.abspath(__file__))
judge = {}
for t in ("t1", "t2"):
    j = json.load(open(f"{N}/judge/{t}.json"))
    for lab, rid in j["labels"].items():
        s = j["scores"][lab]; judge[rid] = (s["correct"], s["scope"], s["tests"], s.get("note", ""))
audit = {}
for f in ("audit.json", "audit-key-high.tsv.json"):
    for r in json.load(open(f"{N}/{f}")): audit[r["id"]] = r
rows = []
for keyf, arm in (("key.tsv", "default"), ("key-high.tsv", "high")):
    for l in open(f"{N}/{keyf}"):
        rid, t, c, r = l.split()
        g = f"{N}/grades/{rid}.json"
        if not os.path.exists(g): rows.append(dict(id=rid, arm=arm, task=t, cond=c, rep=int(r), score=None)); continue
        g = json.load(open(g)); jc, js, jt, note = judge[rid]
        acc = 4 * g["acc_pass"] / max(1, g["acc_pass"] + g["acc_fail"])
        reg = (g["reg_fail"] == 0) + g["static_ok"]
        score = acc + reg + g["red"] + jc + js + jt
        a = audit[rid]
        rows.append(dict(id=rid, arm=arm, task=t, cond=c, rep=int(r), score=round(score, 2), acc=round(acc, 2),
                         suite=int(g["reg_fail"] == 0), static=g["static_ok"], red=g["red"], judge=jc + js + jt,
                         stress=f'{g["stress_pass"]}/{g["stress_pass"]+g["stress_fail"]}', cost=a["cost"], turns=a["turns"],
                         read=a["read_agent_text"], note=note))
json.dump(rows, open(f"{N}/scorecard.json", "w"), indent=1)

def med(arm, t, c):
    v = [r["score"] for r in rows if r["arm"] == arm and r["task"] == t and r["cond"] == c and r["score"] is not None]
    return (st.median(v), len(v)) if v else (None, 0)

def keep(arm, hi, lo):
    ds = []
    for t in ("t1", "t2"):
        (mh, nh), (ml, nl) = med(arm, t, hi), med(arm, t, lo)
        if mh is None or ml is None: return None
        ds.append(mh - ml)
    return any(d >= 2 for d in ds) and all(d >= -1 for d in ds), ds

out = []
for arm in ("default", "high"):
    out.append(f"## arm: {arm}")
    for t in ("t1", "t2"):
        out.append(f"{t}: " + "  ".join(f"{c} med={med(arm,t,c)[0]} (n={med(arm,t,c)[1]})" for c in "ABC"))
    for hi, lo in (("A", "B"), ("B", "C"), ("A", "C")):
        out.append(f"keep {hi}\\{lo}: {keep(arm, hi, lo)}")
print("\n".join(out))
missing = [r["id"] for r in rows if r["score"] is None]
print("ungraded:", len(missing))
