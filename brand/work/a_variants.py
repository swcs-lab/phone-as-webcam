from pathlib import Path
OUT = Path("brand/work/explore4"); OUT.mkdir(exist_ok=True)
BLACK="#111111"
def a(name, sx=36, tx=220, top1=28, top2=64, bottom=228, sw=24, r=30, ga=92, gb=144, dot=(168,146,16)):
    d=(f"M {ga} {top1} H {sx+r} A {r} {r} 0 0 0 {sx} {top1+r} V {bottom-r} A {r} {r} 0 0 0 {sx+r} {bottom} "
       f"H {tx-r} A {r} {r} 0 0 0 {tx} {bottom-r} V {top2+r} A {r} {r} 0 0 0 {tx-r} {top2} H {gb}")
    body=(f'<g fill="none" stroke="{BLACK}" stroke-width="{sw}" stroke-linecap="round" stroke-linejoin="round"><path d="{d}"/></g>'
          f'<circle cx="{dot[0]}" cy="{dot[1]}" r="{dot[2]}" fill="{BLACK}"/>')
    (OUT/f"{name}.svg").write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256">{body}</svg>', encoding="utf-8")
a("a-v1", r=30, ga=92, gb=144)
a("a-v2", r=30, ga=96, gb=144)
a("a-v3", r=30, ga=92, gb=150)
a("a-v4", r=30, ga=96, gb=152, dot=(168,146,17))
