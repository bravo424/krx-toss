"""Fake KRX and Toss servers for testing the collectors offline. Usage: python tools/mock_api.py PORT"""
import json, random, sys
from datetime import date, timedelta
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlparse
D0 = date(2021, 1, 4); days = [D0 + timedelta(i) for i in range(1400)]
HOL = {date(2021, 3, 1), date(2022, 3, 1)}; days = [d for d in days if d.weekday() < 5 and d not in HOL]
r = random.Random(5); px = {}; hist = {}
for i in range(80):
    c = r.uniform(5000, 90000); hist[i] = {}
    for n, d in enumerate(days):
        if i % 20 == 19 and n > 600: break
        base = round(c * 5) if i == 3 and n == 500 else round(c)
        o = base * (1 + r.gauss(0, .006)); c = o * (1 + r.gauss(0, .018))
        hist[i][d] = (round(o), round(max(o, c) * 1.004), round(min(o, c) * .996), round(c), round(c) - base, r.randint(10**4, 10**6)); c = round(c)
flaky = {"n": 0}; tokens = {"live": None, "n": 0}
class S(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def out(self, code, o):
        b = json.dumps(o).encode(); self.send_response(code); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_POST(self):
        f = parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode())
        if f.get("client_secret") != ['s"e&c\\ret']: return self.out(401, {})
        tokens["n"] += 1; tokens["live"] = f"tok{tokens['n']}"; self.out(200, {"access_token": tokens["live"], "expires_in": 3600})
    def do_GET(self):
        u = urlparse(self.path); q = {k: v[0] for k, v in parse_qs(u.query).items()}
        if "bydd_trd" in u.path:
            if self.headers.get("AUTH_KEY") != "k3y": return self.out(401, {})
            flaky["n"] += 1
            if flaky["n"] == 7: return self.out(503, {})
            s = q["basDd"]; d = date(int(s[:4]), int(s[4:6]), int(s[6:])); b = 0 if "stk" in u.path else 1
            return self.out(200, {"OutBlock_1": [dict(ISU_CD=f"{i:05d}0", ISU_NM=f"종목,{i}", TDD_OPNPRC=f"{h[d][0]:,}", TDD_HGPRC=str(h[d][1]), TDD_LWPRC=str(h[d][2]),
                TDD_CLSPRC=str(h[d][3]), CMPPREVDD_PRC=str(h[d][4]), ACC_TRDVOL=str(h[d][5]), ACC_TRDVAL=str(h[d][5] * h[d][3]), LIST_SHRS="1") for i, h in hist.items() if i % 2 == b and d in h]})
        if self.headers.get("Authorization") != f"Bearer {tokens['live']}": return self.out(401, {})
        if tokens["n"] == 1: tokens["live"] = None  # expire the first token once
        i = int(u.path.split("/")[4]) // 10; ds = [d.isoformat() for d in sorted(hist[i], reverse=True)]
        ds = [d for d in ds if d <= q.get("until", "9")]; page = ds[:int(q["count"])]; nxt = ds[len(page)] if len(ds) > len(page) else None
        rec = lambda d, first: {"date": d, "individual": None if first else {"netBuyVolume": "1"}, "foreigner": {"netBuyVolume": str(r.randint(-9999, 9999))}, "institution": {"netBuyVolume": "-5"}}
        self.out(200, {"result": {"nextUntil": nxt, "records": [rec(d, k == 0 and "until" not in q) for k, d in enumerate(page)]}})
HTTPServer(("127.0.0.1", int(sys.argv[1])), S).serve_forever()
