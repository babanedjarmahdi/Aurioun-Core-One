"""Acceptance test for the real-estate Expert reading a listing itself (`listing.read`).

Sends listings to a running Core and checks the Expert's own reading against the expected
record. Use it before and after installing a new adapter: the numbers are the release gate.

    python training/acceptance_listing_read.py --url http://127.0.0.1:7312
    python training/acceptance_listing_read.py --url http://127.0.0.1:7311 --text "..."

Exit code 0 only when every case's required fields match.
"""

from __future__ import annotations

import argparse
import json
import sys
import urllib.request

# The agency listing that exposed the 2.6.0 reader's mistakes (2026-11-29). Every field here
# is stated by the text: two deeds covering parts of one plot, asking and bargain per-metre
# prices, an exchange with a top-up, and two utilities.
CASES = [
    {
        "text": "ارض 40م عرفي 39 مسجل فلاحي فيها الفوراج و تريسيتي طالب 14 للمتر عطاولو 12 "
                "يقبل المبادلة بارض وزيادة مال 100مليون",
        "expect": {
            "property_type": "أرض",
            "status": "مبادلة",
            "area_m2": 79,
            "deed_type": "mixed",
            "price_asking_per_meter": 14000,
            "price_bargain_per_meter": 12000,
            "top_up_million": 100,
            "utilities": ["بئر", "كهرباء"],
        },
    },
    {
        "text": "شقة F3 للكراء في وهران 90م² 5 ملاين في الشهر عقد موثق قريب من البحر",
        "expect": {"property_type": "شقة", "status": "للإيجار", "area_m2": 90, "deed_type": "acte_notarie"},
    },
    {
        "text": "منزل للبيع بغرداية 180م² 950 مليون عقد مسجل 0551234567",
        "expect": {"property_type": "منزل", "status": "متوفر", "area_m2": 180,
                   "deed_type": "acte_notarie", "price_asking_total": 950},
    },
]


def call(url: str, capability: str, body: dict) -> dict:
    payload = json.dumps({"id": 1, "op": "invoke", "capability": capability, "input": body},
                         ensure_ascii=False).encode("utf-8")
    req = urllib.request.Request(url + "/v1/invoke", data=payload,
                                 headers={"Content-Type": "application/json"})
    return json.loads(urllib.request.urlopen(req, timeout=120).read().decode("utf-8"))


def flat(reading: dict) -> dict:
    """The Expert's JSON in the flat keys the cases compare against.

    `listing.read` answers `{"property_type": {"label","confidence"}, "price_*": ..., "phone": ...,
    "detail": {area_m2, area_parts, deed_type, status, utilities, location, price_bargain,
    price_estimated, deal, ...}}`; the acceptance keys are derived from both.
    """
    if reading.get("abstain"):
        return {"abstain": True}
    d = reading.get("detail") or {}
    pt = reading.get("property_type")
    label = pt.get("label") if isinstance(pt, dict) else pt
    asking = {"per_meter": reading.get("price_per_meter"), "total_million": reading.get("price_in_million")}
    bargain = d.get("price_bargain") or reading.get("price_bargain") or {}
    estimated = d.get("price_estimated") or reading.get("price_estimated") or {}
    deal = d.get("deal") or reading.get("deal") or {}
    return {
        "property_type": label,
        "status": d.get("status") or reading.get("status"),
        "area_m2": d.get("area_m2") if d.get("area_m2") is not None else reading.get("area_m2"),
        "deed_type": d.get("deed_type") or reading.get("deed_type"),
        "price_asking_per_meter": asking.get("per_meter"),
        "price_asking_total": asking.get("total_million"),
        "price_bargain_per_meter": bargain.get("per_meter") if isinstance(bargain, dict) else None,
        "price_asking_total_est": estimated.get("total_million") if isinstance(estimated, dict) else None,
        "top_up_million": deal.get("top_up_million") if isinstance(deal, dict) else None,
        "utilities": d.get("utilities") if d.get("utilities") is not None else reading.get("utilities"),
        "location": d.get("location") or reading.get("location"),
        "phone": reading.get("phone"),
        "area_parts": d.get("area_parts"),
    }


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", default="http://127.0.0.1:7312")
    ap.add_argument("--capability", default="listing.read")
    ap.add_argument("--text", action="append", default=[], help="extra listing to print (no expectation)")
    a = ap.parse_args()

    failures = 0
    for n, case in enumerate(CASES, 1):
        out = call(a.url, a.capability, {"texts": [case["text"]]})
        res = out.get("output") or out.get("result") or {}
        reading = (res.get("readings") or res.get("extractions") or [None])[0]
        got = flat(reading or {})
        bad = []
        for k, want in case["expect"].items():
            have = got.get(k)
            ok = (have == want) if not isinstance(want, float) else (
                have is not None and abs(float(have) - want) <= 1e-6)
            if not ok:
                bad.append(f"{k}: want {want!r}, got {have!r}")
        print(f"case {n}: {'PASS' if not bad else 'FAIL'}  {case['text'][:50]}...")
        print("   ", json.dumps(got, ensure_ascii=False))
        for b in bad:
            print("    -", b)
        failures += bool(bad)

    for t in a.text:
        out = call(a.url, a.capability, {"texts": [t]})
        res = out.get("output") or out.get("result") or {}
        reading = (res.get("readings") or res.get("extractions") or [None])[0]
        print("extra:", json.dumps(flat(reading or {}), ensure_ascii=False))

    print(f"\n{failures} case(s) failed")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    raise SystemExit(main())
