"""Regenerate M1-03 flat and M1-07 articulated VOX fixtures with Python 3.10+."""
from pathlib import Path
from struct import pack


OUT = Path(__file__).resolve().parents[1] / "assets/base/vox"

# Fixed index families from the project material sheet. The fourth component
# is assigned by MATL, never borrowed from MagicaVoxel's color alpha.
COLORS = {
    1: "302f32",
    2: "634936 745540 836346 8d6d4b 997953 a0835f ae9069 b39b77",
    10: "bfa073 c8ae7e d6bd8c e4cf9f",
    14: "636465 797975 8e8e85 98968d",
    18: "464f53 51595c 686c68 747970 8a8c7f 9b9b89",
    24: "44552e 536436 65783d 778d4c 8a9952 959f5b a0a962 abb16c",
    32: "d8e1e3 f6f6f0",
    34: "33383c 414649 494f52 55595b",
    38: "81776a 958a7a a7a08f b6a88f c6b79c d7c7aa e9dabb f9eccf",
    46: "45494c 555959 676965 7a7a72 8f8979 a8a292",
    52: "713a33 833f32 914435 9d4b38 ad553c b45d42 c06b4c d4805d",
    60: "362520 47352b 654333 755137 865f40 a47348 bd8d53 dba867",
    68: "502e24 713923 954e29 a25b30 c37842 da9a57",
    74: "193842 63a3ae",
    76: "77654c 968266 b19d76 c3b383",
    80: "192731 283b44 36535a 45646a 4f7779 66938c 8ab5a4 a9cabb",
    88: "27302b 363f30 444c36 535c3d 626e45 768351 8f995e b6ba83",
    96: "2c362c 3e472e 4d5836 5c6841 697447 7b8653 929c62 acb378",
    104: "333926 404730 535e37 626d3e 738047 829255 9ca365 b2b87d",
    112: "313824 434a2e 535e39 626f40 73824a 859356 95a465 b2bd82",
    120: "11191a 1f2422 292e2a 363b33",
    124: "1a1d1a 2a2c28 3a3e36 56574c",
    128: "242723 353a35 464b47 5e6562",
    132: "65432b 8b5a30",
    134: "ae7d35 c69e4c",
    158: "464947 6b716d a4aa9d d1d2b2 d99b3c f7c86d",
}


def chunk(name, body, children=b""):
    return name + pack("<II", len(body), len(children)) + body + children


def string(s):
    data = s.encode("ascii")
    return pack("<I", len(data)) + data


def materials():
    colors = [bytes(4)] * 256
    props = []
    for first, swatches in COLORS.items():
        for i, value in enumerate(swatches.split(), first):
            colors[i] = bytes.fromhex(value + "ff")
            glass = i in (74, 75)
            metal = 80 <= i <= 119 or 124 <= i <= 131 or 158 <= i <= 163
            kind = "_glass" if glass else "_metal" if metal else "_diffuse"
            rough = "0.16" if glass else "0.58" if metal else "0.84"
            fields = {"_type": kind, "_rough": rough}
            if metal:
                fields["_metal"] = "0.42"
            props.append(chunk(b"MATL", pack("<II", i, len(fields)) + b"".join(
                string(k) + string(v) for k, v in fields.items())))
    return chunk(b"RGBA", b"".join(colors[1:] + [colors[0]])) + b"".join(props)


class Shape:
    def __init__(self, x, y, z):
        self.size = x, y, z
        self.cells = {}

    def box(self, x1, x2, y1, y2, z1, z2, color):
        # Inclusive coordinates in game space. Zero carves an opening.
        for z in range(z1, z2+1):
            for y in range(y1, y2+1):
                for x in range(x1, x2+1):
                    if color:
                        self.cells[x, y, z] = color
                    else:
                        self.cells.pop((x, y, z), None)

    def chunks(self):
        x, y, z = self.size
        voxels = bytearray()
        for (u, v, w), color in sorted(self.cells.items()):
            if not (0 <= u < x and 0 <= v < y and 0 <= w < z):
                raise ValueError((self.size, u, v, w))
            voxels.extend((u, z-1-w, v, color))
        chunks = chunk(b"SIZE", pack("<III", x, z, y))
        chunks += chunk(b"XYZI", pack("<I", len(self.cells)) + voxels)
        return chunks

    def save(self, name):
        chunks = self.chunks()
        (OUT / (name + ".vox")).write_bytes(
            b"VOX " + pack("<I", 150) + chunk(b"MAIN", b"", chunks + materials()))


def tank():
    s = Shape(28, 24, 80)
    b = s.box
    # Two articulated-looking bands with return wheels, exposed hubs and cleats.
    for base in (0, 23):
        outer = 0 if base == 0 else 27
        inward = 1 if base == 0 else -1
        for z in range(56):
            inset = max(0, 3 - min(z, 55-z))
            b(base, base+4, inset, 7, z, z, 124)
            b(base, base+4, inset, inset, z, z, 127 if z % 3 == 0 else 125)
            b(base, base+4, 7, 7, z, z, 126 if z % 3 else 127)
        # Recess the road wheels into the track. The raised central cap
        # lines up with the local shader's hub centre, at 4.5 + 7n.
        b(outer, outer, 1, 6, 2, 54, 0)
        for hub in range(4, 54, 7):
            for y in range(1, 7):
                for z in range(hub-3, hub+4):
                    d = (2*y-7)**2 + 4*(z-hub)**2
                    if d <= 37:
                        col = 102 if d <= 5 else 90 if d <= 22 else 122
                        if d <= 5 or d >= 23:
                            s.cells[outer, y, z] = col
                        s.cells[outer + inward, y, z] = col
        # Close both sprocket returns and stagger the exposed track shoes.
        for z in (1, 54):
            b(outer, outer, 3, 6, z, z, 125)
        for z in range(3, 54, 3):
            b(outer, outer, 1, 1, z, z, 127)
        b(base, base+4, 8, 8, 1, 53, 90)
        for z in range(3, 51, 7):
            b(base, base+4, 7, 9, z, z+5, 99 if z % 2 else 100)
            b(outer, outer, 9, 9, z, z+4, 102)
            b(outer, outer, 8, 8, z+1, z+1, 158)
    b(5, 22, 3, 9, 1, 54, 89)
    for y in range(6, 12):
        b(3, 24, y, y, 1+(y-6)//2, 55-(y-6)*2, 97+y%4)
    # Angle both ends of the upper hull in plan view. The lower side runs
    # still support the skirt modules where the glacis narrows.
    for y in range(9, 12):
        front = 55 - (y-6)*2
        rear = 1 + (y-6)//2
        for x in range(3, 7):
            for side in (x, 27-x):
                b(side, side, y, y, front-(6-x), front, 0)
                if x < 5:
                    b(side, side, y, y, rear, rear+4-x, 0)
    # Rear engine deck, exhaust pipes, split grilles and lamp guards.
    b(4, 23, 12, 12, 4, 17, 92)
    for x in (5, 15):
        b(x, x+7, 11, 11, 5, 15, 128)
        b(x, x+7, 12, 12, 5, 15, 0)
        for z in range(6, 16, 2):
            b(x, x+7, 12, 12, z, z, 131)
    for x in (5, 20):
        b(x, x+2, 6, 8, 0, 1, 129)
        b(x+1, x+1, 7, 7, 0, 0, 120)
        b(x, x+2, 10, 11, 46, 48, 89)
        b(x, x+1, 11, 11, 48, 48, 163)
    # Paired mudguards, strapped bins, towing lugs and glacis hatch.
    for left in (True, False):
        def plate(a, c, low, high, back, front, mat):
            lo, hi = (a, c) if left else (27-c, 27-a)
            b(lo, hi, low, high, back, front, mat)
        for z in (6, 17, 28):
            plate(3, 4, 10, 11, z, z+8, 92)
            plate(3, 5, 12, 12, z, z+8, 91)
            for u in (z+1, z+7):
                plate(3, 5, 12, 12, u, u, 88)
        plate(6, 8, 5, 6, 54, 55, 90)
        plate(7, 7, 6, 6, 55, 55, 0)
        plate(4, 4, 10, 11, 46, 47, 91)
    b(10, 17, 12, 12, 41, 44, 98)
    for x in (10, 13, 16):
        b(x, x+1, 12, 12, 44, 44, 74)
    # Chamfered, asymmetrically camouflaged composite turret.
    b(6, 21, 12, 12, 18, 40, 88)
    for y in range(13, 20):
        taper = max(0, y-16)
        for z in range(16+taper, 45-taper):
            cut = max(0, 22-z, z-36) // 2 + taper//2
            for x in range(3+cut, 25-cut):
                shade = (x//4 + z//6 + y//3) % 5
                s.cells[x, y, z] = 113 + shade//2 + (y == 19)
    # Forward cheeks taper into the mantlet and step back over the roof.
    for z in range(35, 44):
        for y in range(14, 19):
            edge = 2 + (z-35)//2 + (y-14)//2
            if z <= 44-max(0, y-16):
                for x in range(edge, edge+2):
                    for face in (x, 27-x):
                        s.cells[face, y, z] = 112 + (z//3 + y//2) % 4
    for x in (2, 23):
        for z in (21, 27, 33):
            b(x, x+2, 14, 17, z, z+4, 107 if z == 27 else 108)
            b(x, x+2, 18, 18, z, z+4, 110)
    b(6, 21, 14, 17, 13, 16, 91)
    for x in range(7, 22, 4):
        b(x, x, 14, 17, 13, 16, 89)
    for x, z in ((9, 26), (18, 32)):
        for dz in range(-3, 4):
            r = 3 if abs(dz) < 2 else 2 if abs(dz) == 2 else 1
            b(x-r, x+r, 20, 20, z+dz, z+dz, 102)
        b(x-1, x+1, 21, 21, z+1, z+2, 89)
        b(x-1, x+1, 21, 21, z+2, z+2, 75)
    # Open bustle rail and two separate tool boxes. Keep the minimum
    # turret Z at 13 and the roof fittings below the 24-cell ceiling.
    b(6, 21, 15, 16, 13, 14, 0)
    for x in range(6, 22, 5):
        b(x, x, 14, 18, 13, 15, 89)
    b(6, 21, 18, 18, 13, 13, 90)
    for x in (7, 17):
        b(x, x+3, 15, 18, 14, 16, 92)
        b(x+1, x+1, 18, 18, 14, 16, 89)
    # Commander cupola, hatch hinge, protected optics and radio mast.
    b(7, 11, 21, 21, 24, 27, 100)
    b(8, 10, 22, 22, 24, 27, 91)
    b(8, 10, 21, 21, 28, 28, 75)
    b(7, 11, 21, 21, 23, 23, 88)
    b(17, 19, 21, 21, 29, 29, 89)
    b(5, 7, 20, 20, 21, 22, 89)
    b(6, 6, 21, 23, 21, 21, 158)
    b(14, 17, 20, 21, 36, 38, 103)
    b(15, 16, 21, 21, 38, 38, 74)
    # External launch tubes are carried by the side armour.
    for x in (2, 24):
        for z in (29, 32, 35):
            b(x, x+1, 18, 19, z, z+1, 89)
            b(x, x+1, 20, 20, z+1, z+1, 120)
    b(11, 16, 14, 18, 41, 47, 105)
    b(12, 15, 15, 17, 45, 52, 107)
    b(13, 14, 15, 16, 52, 79, 90)
    for z, length in ((53, 1), (60, 4), (75, 4)):
        b(12, 15, 15, 17, z, z+length, 91 if z < 75 else 89)
    b(13, 14, 15, 16, 79, 79, 120)
    return s

def save_parts(source):
    # Padded even sizes put the origin on a voxel boundary. Offsets are
    # parent-relative and are converted from +Y up to MagicaVoxel +Z up.
    chassis, left, right, turret, barrel = parts = [
        Shape(22, 14, 56), Shape(6, 10, 58), Shape(6, 10, 58),
        Shape(24, 12, 34), Shape(6, 6, 70)]
    for (x, y, z), color in source.cells.items():
        if y >= 13:
            if z >= 45:
                barrel.cells[x-11, y-13, z-10] = color
            else:
                turret.cells[x-2, y-13, z-13] = color
        elif y < 10 and x <= 4:
            left.cells[x, y, z] = color
        elif y < 10 and x >= 23:
            # Store this model backwards: the actual nTRN restores yaw 180.
            right.cells[27-x, y, 57-z] = color
        else:
            chassis.cells[x-3, y, z] = color

    def attrs(**values):
        return pack("<I", len(values)) + b"".join(
            string(k) + string(v) for k, v in values.items())

    def node(i, name, xyz, child, rotation=4):
        x, y, z = xyz
        frame = attrs(_t=f"{x} {-z} {y}", _r=str(rotation))
        trn = chunk(b"nTRN", pack("<I", i) + attrs(_name=name)
                    + pack("<Iiii", i+1, -1, -1, 1) + frame)
        header = pack("<II", i+1, 0)
        if isinstance(child, tuple):
            return trn + chunk(b"nGRP", header + pack("<I", len(child))
                               + b"".join(pack("<I", j) for j in child))
        return trn + chunk(b"nSHP", header + pack("<III", 1, child, 0))

    chunks = b"".join(p.chunks() for p in parts)
    chunks += node(0, "chassis", (0, 0, 0), (2, 4, 6, 8))
    chunks += node(2, "body", (0, 7, 0), 0)
    chunks += node(4, "track_l", (-11, 5, 1), 1)
    chunks += node(6, "track_r", (11, 5, 1), 2, 52)
    chunks += node(8, "turret", (0, 13, 2), (10, 12))
    chunks += node(10, "cupola", (0, 6, 0), 3)
    chunks += node(12, "barrel", (0, 3, 15), 4)
    (OUT / "tank_parts.vox").write_bytes(
        b"VOX " + pack("<I", 200) + chunk(b"MAIN", b"", chunks + materials()))


def building():
    s = Shape(56, 60, 48)
    b = s.box
    # Two-storey workshop, bonded red brick, limestone trim and copper roof.
    b(2, 53, 0, 1, 2, 45, 48)
    b(3, 52, 2, 41, 3, 44, 54)
    b(5, 50, 2, 41, 5, 42, 0)
    for x, y, z in s.cells:
        if y >= 2:
            u = x if z in (3, 44) else z
            brick = (u + 3*(y//3 % 2))//6
            s.cells[x,y,z] = 53 + (brick*13 + y//3*17) % 5
    for y in (2, 21, 41):
        b(2, 53, y, y+1, 2, 45, 43)
        if y != 2:
            b(4, 51, y, y+1, 4, 43, 62)
    for x in (2, 50):
        for z in (2, 42):
            b(x, x+3, 3, 40, z, z+3, 41)
            for y in range(4, 41, 5):
                b(x, x+3, y, y, z, z+3, 43)
    # Recessed glazing and transoms on all four elevations.
    for y in (6, 25):
        for side in (False, True):
            def face(a, d, h, k, start, end, mat):
                if side:
                    b(start, end, h, k, a, d, mat)
                else:
                    b(a, d, h, k, start, end, mat)
            for back, inner, outer in ((True, 4, 3), (False, 51, 52) if side else (False, 43, 44)):
                for u in ((11, 23, 35) if side else (10, 21, 33, 44)):
                    if not side and not back and y == 6 and u in (21, 33):
                        continue
                    face(u-3, u+3, y, y+11, inner, inner, 74)
                    face(u-3, u+3, y, y+11, outer, outer, 0)
                    face(u-3, u+3, y+8, y+11, inner, inner, 75)
                    face(u, u, y, y+11, outer, outer, 44)
                    face(u-3, u+3, y+7, y+7, outer, outer, 44)
                    edge = outer + (-1 if back else 1)
                    for k in (y-1, y+12):
                        face(u-4, u+4, k, k, edge, edge, 44)
    b(21, 34, 2, 18, 43, 45, 43)
    b(23, 32, 2, 17, 43, 45, 0)
    # Sliding double doors parked at the sides, with glazed upper lights.
    # Keep the central 8 x 16 cells clear above the indoor floor.
    for start in (20, 32):
        for x in range(start, start+4):
            b(x, x, 2, 17, 46, 46, 68+x%3)
        b(start+1, start+2, 12, 16, 46, 46, 75)
        for y in (3, 10, 17):
            b(start, start+3, y, y, 46, 46, 80)
        b(start+2, start+2, 8, 9, 47, 47, 163)
    b(20, 35, 18, 18, 46, 46, 80)
    b(20, 35, 18, 18, 45, 47, 83)
    b(21, 34, 0, 0, 46, 47, 50)
    b(21, 34, 1, 1, 45, 46, 51)
    # Gable roof, folded seams and an inset clock on the street facade.
    for x in range(56):
        top = 43 + min(x, 55-x)//2
        if 3 <= x <= 52:
            for z in (3, 44):
                b(x, x, 43, top, z, z, 55)
        b(x, x, top, top+1, 0, 47, 82 if (x//6)%2 else 83)
        for z in range(1, 48, 6):
            b(x, x, top+2, top+2, z, z, 85)
    b(26, 29, 57, 58, 0, 47, 84)
    for x in range(24, 32):
        for y in range(44, 52):
            d = (2*x-55)**2 + (2*y-95)**2
            if d <= 53:
                b(x, x, y, y, 45, 45, 45 if d <= 32 else 80)
    b(27, 27, 47, 50, 46, 46, 80)
    b(27, 29, 47, 47, 46, 46, 80)
    for x, z in ((9, 9), (41, 31)):
        b(x, x+4, 43, 58, z, z+4, 53)
        b(x-1, x+5, 58, 59, z-1, z+5, 42)
        b(x+1, x+3, 59, 59, z+1, z+3, 80)
    # Tool room and office with high internal glazing. The entire front
    # aisle is open, including the x=18 through-wall probe on the ground floor.
    for floor, wall in ((4, 37), (23, 17)):
        b(wall, wall, floor, floor+15, 5, 30, 63)
        b(wall, wall, floor, floor+14, 17, 25, 0)
        for z in (6, 14, 16, 26, 30):
            b(wall, wall, floor, floor+15, z, z, 61)
        b(wall, wall, floor+7, floor+12, 7, 13, 74)
        b(wall, wall, floor+7, floor+12, 10, 10, 64)
        b(wall, wall, floor+9, floor+9, 7, 13, 64)

    def bench(x, y, z, width):
        # Braced wood trestles and a projecting iron vise.
        for u in (x+1, x+width-2):
            for v in (z+1, z+4):
                b(u, u, y, y+5, v, v, 61)
            b(u, u, y+4, y+5, z, z+5, 64)
        b(x+1, x+width-2, y+1, y+1, z+1, z+1, 62)
        b(x, x+width-1, y+6, y+6, z, z+5, 65)
        b(x+2, x+4, y+7, y+8, z+3, z+5, 80)
        b(x+3, x+3, y+7, y+7, z+6, z+6, 82)

    bench(7, 4, 6, 13)
    bench(39, 4, 6, 10)
    bench(7, 23, 6, 9)
    bench(33, 23, 7, 15)
    for x, y, z in ((7, 4, 30), (43, 4, 24), (39, 23, 31)):
        b(x, x+5, y, y+5, z, z+5, 63)
        for u in (x, x+5):
            b(u, u, y, y+5, z, z+5, 65)
        for h in (y, y+5):
            b(x, x+5, h, h, z, z, 66)
            b(x, x+5, h, h, z+5, z+5, 66)
    # Raised copper dormers follow each pitch. The apron meets the
    # parent roof at every column, including beneath the projecting sill.
    for side, mid in ((0, 23), (1, 13), (1, 25)):
        for u in range(5, 20):
            x = u if side == 0 else 55-u
            for dz in range(-4, 5):
                eave = 54 - abs(dz)//2
                foot = 44 + u//2
                if foot > eave:
                    continue
                z = mid+dz
                if u == 6 or abs(dz) == 4:
                    b(x, x, foot, eave, z, z, 64)
                b(x, x, eave, eave+1, z, z, 85 if dz == 0 else 83)
        x = 6 if side == 0 else 49
        b(x, x, 48, 51, mid-3, mid+3, 75)
        b(x, x, 48, 51, mid, mid, 44)
        b(x, x, 50, 50, mid-3, mid+3, 44)
        b(x-1, x+1, 47, 47, mid-4, mid+4, 43)
    # Fascia, downpipes, lower chimney collars and flue openings.
    for x in (1, 54):
        b(x, x, 42, 43, 1, 46, 80)
        for z in (4, 43):
            b(x, x, 2, 42, z, z, 81)
            for y in (4, 19, 38):
                b(1 if x == 1 else 52, 3 if x == 1 else 54, y, y, z, z, 84)
    for x, z in ((9, 9), (41, 31)):
        b(x-1, x+5, 56, 56, z-1, z+5, 55)
        b(x+1, x+3, 57, 59, z+1, z+3, 0)
        b(x+1, x+3, 56, 56, z+1, z+3, 80)
    # Preserve through-wall fixture and a continuous two-metre entry.
    assert not any((x, y, z) in s.cells for x in range(24, 32)
                   for y in range(4, 18) for z in range(8, 48))
    assert not any((18, 15, z) in s.cells for z in range(5, 43))
    assert not any((x, y, z) in s.cells for x in range(17, 20)
                   for y in range(14, 17) for z in range(45, 48))
    return s


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    swatches = Shape(16, 1, 16)
    for base, group in COLORS.items():
        for i, _ in enumerate(group.split(), base):
            swatches.cells[i % 16, 0, i // 16] = i
    swatches.save("master_palette")
    vehicle = tank()
    vehicle.save("tank_test")
    save_parts(vehicle)
    building().save("building_test")
