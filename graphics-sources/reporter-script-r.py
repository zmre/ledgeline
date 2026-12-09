"""Draws Ledgeline Reporter's "r" as SVG path data, so the logo needs no font.

Adapted from invoicer-script-i.py (the same pen model, kept in step by hand):
each stroke is a cubic-Bezier centreline swept by a pen, an elliptical broad
nib at 35 degrees ("brush", "bold") or a round pen ("sans", "italic").

    python3 graphics-sources/reporter-script-r.py sans-light [CX BASE XH]

prints the `d` of the "r" (variant, then optionally stem x, baseline y and
x-height in the logo's 1140.47 viewBox units; each variant's LOGO_ARGS is
its default place in the logo). Paste the output into
graphics-sources/ledgeline-reporter-logo-no-word{,-no-bg}.svg and
assets/LedgelineReporter.icon/Assets/r.svg, then run `just icons`.

The logo uses "sans-light" (Patrick, 2026-12-08: the script "r" read as a
lambda or an "x" at 16-32px; "sans" at full weight looked heavier than the
"i"). The other variants are the review's candidates: "sans" (the heavier pen),
"italic" (spur and drop terminal), "bold" (heavy brush nib, cut terminal)
and "brush" (the first draft, script with a curled foot and ball).
"""

import math, sys

def bez(p, t):
    a,b,c,d = p; mt = 1-t
    return tuple(mt**3*a[i] + 3*mt*mt*t*b[i] + 3*mt*t*t*c[i] + t**3*d[i] for i in (0,1))

def sample(chain, n):
    pts = []
    for k, seg in enumerate(chain):
        for j in range(n + (1 if k == len(chain)-1 else 0)):
            pts.append(bez(seg, j/n))
    return pts

NIB = None
def outline(pts, width, taper0, taper1):
    """width(phi) -> pen width for direction phi; taper fractions shrink the ends."""
    N = len(pts); L = [0.0]
    for i in range(1, N): L.append(L[-1] + math.dist(pts[i], pts[i-1]))
    tot = L[-1]; left = []; right = []; ws = []
    for i, p in enumerate(pts):
        a = pts[max(i-1, 0)]; b = pts[min(i+1, N-1)]
        phi = math.atan2(b[1]-a[1], b[0]-a[0])
        w = width(phi); s = L[i]/tot
        if taper0 and s < taper0: w *= 0.35 + 0.65*math.sin(s/taper0*math.pi/2)
        if taper1 and s > 1-taper1: w *= 0.35 + 0.65*math.sin((1-s)/taper1*math.pi/2)
        nx, ny = -math.sin(phi), math.cos(phi)
        if NIB:  # elliptical nib: the support point of the ellipse along the normal
            th, A, B = NIB; k = w/width(phi)  # taper scales the nib
            c, sn = math.cos(th), math.sin(th)
            u, v = nx*c+ny*sn, -nx*sn+ny*c        # normal in nib axes
            h = math.hypot(A*u, B*v)
            ox, oy = (A*A*u)/h, (B*B*v)/h        # support point in nib axes
            dx, dy = (ox*c - oy*sn)*k, (ox*sn + oy*c)*k
            left.append((p[0]+dx, p[1]+dy)); right.append((p[0]-dx, p[1]-dy)); ws.append((2*math.hypot(dx,dy), phi))
        else:
            left.append((p[0]+nx*w/2, p[1]+ny*w/2)); right.append((p[0]-nx*w/2, p[1]-ny*w/2)); ws.append((w, phi))
    left, right = unloop(left), unloop(right)
    def cap(c, w, phi, sgn):
        return [(c[0]+w/2*math.cos(phi+sgn*(math.pi/2 - math.pi*k/32)), c[1]+w/2*math.sin(phi+sgn*(math.pi/2 - math.pi*k/32))) for k in range(1, 32)]
    def ecap(c, k, phi, fwd):
        """Half of the (scaled) nib ellipse from the left support point to the
        right one, round the side facing `fwd` (the stroke's direction there)."""
        th, A, B = NIB; ct, st = math.cos(th), math.sin(th)
        nx, ny = -math.sin(phi), math.cos(phi)
        u, v = nx*ct+ny*st, -nx*st+ny*ct
        t0 = math.atan2(B*v, A*u)
        P = lambda t: (c[0]+k*(A*math.cos(t)*ct - B*math.sin(t)*st), c[1]+k*(A*math.cos(t)*st + B*math.sin(t)*ct))
        m = P(t0 - math.pi/2); sgn = -1 if ((m[0]-c[0])*fwd[0] + (m[1]-c[1])*fwd[1]) > 0 else 1
        return [P(t0 + sgn*math.pi*j/16) for j in range(1, 16)]
    w1, p1 = ws[-1]; w0, p0 = ws[0]
    if NIB:
        # scale factor = ratio of actual offset to full nib offset
        def kscale(i, phi):
            th, A, B = NIB; nx, ny = -math.sin(phi), math.cos(phi)
            ct, st = math.cos(th), math.sin(th); u, v = nx*ct+ny*st, -nx*st+ny*ct
            full = math.hypot(A*A*u, B*B*v)/math.hypot(A*u, B*v)
            return (ws[i][0]/2)/full
        poly = (left + ecap(pts[-1], kscale(-1, p1), p1, (math.cos(p1), math.sin(p1))) + right[::-1]
                + ecap(pts[0], kscale(0, p0), p0 + math.pi, (-math.cos(p0), -math.sin(p0))))
    else:
        poly = left + cap(pts[-1], w1, p1, 1) + right[::-1] + cap(pts[0], w0, p0 + math.pi, 1)
    return poly

def _seg_x(p, q, r, s):
    d = (q[0]-p[0])*(s[1]-r[1]) - (q[1]-p[1])*(s[0]-r[0])
    if abs(d) < 1e-12: return None
    t = ((r[0]-p[0])*(s[1]-r[1]) - (r[1]-p[1])*(s[0]-r[0]))/d
    u = ((r[0]-p[0])*(q[1]-p[1]) - (r[1]-p[1])*(q[0]-p[0]))/d
    return (p[0]+t*(q[0]-p[0]), p[1]+t*(q[1]-p[1])) if 0 < t < 1 and 0 < u < 1 else None

def unloop(pl):
    """Cut the swallowtail loops an offset curve makes on the inside of a turn
    tighter than half the pen width."""
    i = 0
    while i < len(pl)-1:
        for j in range(len(pl)-2, i+1, -1):
            x = _seg_x(pl[i], pl[i+1], pl[j], pl[j+1])
            if x:
                pl = pl[:i+1] + [x] + pl[j+1:]
                break
        i += 1
    return pl

def area(poly):
    return sum(poly[i][0]*poly[i-1][1] - poly[i-1][0]*poly[i][1] for i in range(len(poly)))/2

def ellipse(c, rx, ry, rot, n=96):
    r = math.radians(rot)
    return [(c[0]+rx*math.cos(t)*math.cos(r)-ry*math.sin(t)*math.sin(r), c[1]+rx*math.cos(t)*math.sin(r)+ry*math.sin(t)*math.cos(r)) for t in (2*math.pi*k/n for k in range(n))]

def to_path(polys, xform):
    out = []
    for poly in polys:
        q = [xform(p) for p in poly]
        if area(q) < 0: q = q[::-1]
        out.append("M" + "L".join(f"{x:.1f},{y:.1f}" for x, y in q) + "Z")
    return "".join(out)

V = sys.argv[1]
# Local units: baseline y=0, x-height 1, y up. Slant applied afterwards.
# Every variant has a stem and an arm (the shoulder) sprung from it; they
# differ in pen, slant, entry and terminal. LOGO_ARGS is where each sits in
# the logo (stem x, baseline y, x-height), used when no position is given.
ball = []
if V == "brush":      # the first draft: broad-nib script, curled foot, ball
    nib_angle, W, r = math.radians(35), 0.32, 0.36
    NIB = (nib_angle, W/2, W*r/2); pen = lambda phi: 1.0
    entry = [[(-0.62,0.04),(-0.40,0.18),(-0.12,0.55),(0.0,1.0)]]
    stem  = [[(0.0,1.0),(-0.01,0.66),(-0.03,0.36),(-0.03,0.16)],
             [(-0.03,0.16),(-0.03,0.02),(0.10,-0.05),(0.26,0.08)]]
    arm   = [[(-0.03,0.52),(0.04,0.82),(0.16,1.02),(0.34,1.02)],
             [(0.34,1.02),(0.43,1.02),(0.49,0.98),(0.50,0.90)]]
    strokes = [outline(sample(entry,90), pen, 0.35, 0), outline(sample(stem,90), pen, 0, 0.30),
               outline(sample(arm,90), pen, 0.30, 0)]
    ball = [ellipse((0.49,0.86), 0.13, 0.11, 35)]
    slant = 14; LOGO_ARGS = (790, 884, 230)
elif V in ("sans", "sans-light"):  # upright monoline: round pen, plain stem, open arm
    w = 0.36 if V == "sans" else 0.28   # sans-light: ~22% lighter, near the "i"'s weight
    pen = lambda phi: w
    stem  = [[(0.0,1.0),(0.0,0.70),(0.0,0.45),(0.0,w/2)]]
    arm   = [[(0.0,0.58),(0.05,0.88),(0.22,1.0),(0.42,1.0)],
             [(0.42,1.0),(0.52,1.0),(0.60,0.97),(0.66,0.91)]]
    strokes = [outline(sample(stem,90), pen, 0, 0), outline(sample(arm,90), pen, 0, 0)]
    slant = 6; LOGO_ARGS = (745, 895, 260)
elif V == "italic":   # monoline italic: a spur in, a heavy stem, arm into a drop
    pen = lambda phi: 0.32
    entry = [[(-0.30,0.74),(-0.20,0.84),(-0.08,0.96),(0.0,1.0)]]
    stem  = [[(0.0,1.0),(-0.01,0.70),(-0.02,0.45),(-0.02,0.16)]]
    arm   = [[(-0.01,0.56),(0.05,0.86),(0.22,1.0),(0.40,1.0)],
             [(0.40,1.0),(0.52,1.0),(0.60,0.96),(0.63,0.88)]]
    strokes = [outline(sample(entry,40), pen, 0, 0), outline(sample(stem,60), pen, 0, 0),
               outline(sample(arm,60), pen, 0, 0)]
    ball = [ellipse((0.62,0.86), 0.17, 0.17, 0)]
    slant = 12; LOGO_ARGS = (742, 895, 250)
elif V == "bold":     # the brush pen made heavy: no entry, a brush-cut terminal
    nib_angle, W, r = math.radians(35), 0.46, 0.55
    NIB = (nib_angle, W/2, W*r/2); pen = lambda phi: 1.0
    stem  = [[(0.0,1.04),(-0.01,0.70),(-0.02,0.40),(-0.02,0.06)]]
    arm   = [[(0.03,0.62),(0.08,0.88),(0.22,1.0),(0.40,1.0)],
             [(0.40,1.0),(0.50,1.0),(0.58,0.96),(0.62,0.86)]]
    strokes = [outline(sample(stem,90), pen, 0, 0), outline(sample(arm,90), pen, 0, 0)]
    slant = 10; LOGO_ARGS = (735, 880, 255)
else:
    sys.exit(f"unknown variant {V!r}: brush, sans, sans-light, italic or bold")
cx, base, xh = [float(a) for a in sys.argv[2:5]] if len(sys.argv) >= 5 else LOGO_ARGS
t = math.tan(math.radians(slant))
xform = lambda p: (cx + (p[0] + p[1]*t)*xh, base - p[1]*xh)
print(to_path(strokes + ball, xform))
