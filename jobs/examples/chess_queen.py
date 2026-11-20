"""Procedural chess queen build script for blender_model.py.

Runs INSIDE Blender (exec'd by the model's stage script after a
clean-slate wipe). Builds the queen body as a manual lathe: a
(radius, z) profile revolved with pure math (64 radial segments,
ring-by-ring vertices, quad faces between rings, triangle fans
capping the bottom and top centers). No operators or modifiers
for the body, so the mesh is deterministic across Blender 4.2
and 5.2. The crown is primitive spheres/cones (Gold material).

Two node materials: "Ivory" for the body, "Gold" for the collar
band (faces whose average z is 0.70..0.87) and all crown pieces.

No camera or lights are added here; the driver stages those.
Imports: bpy, math, mathutils only.
"""

import math

import bpy
from mathutils import Vector  # noqa: F401  (allowed import surface)

SEGMENTS = 64

# (radius, z) profile, base to crown rim. ~1.5 units tall overall
# (crown ornaments reach ~1.7), base radius 0.46.
PROFILE = [
    (0.0, 0.0),
    (0.46, 0.0),
    (0.46, 0.03),
    (0.43, 0.06),
    (0.40, 0.10),
    (0.335, 0.15),
    (0.295, 0.22),
    (0.26, 0.38),
    (0.245, 0.55),
    (0.26, 0.66),
    (0.335, 0.72),
    (0.35, 0.79),
    (0.315, 0.85),
    (0.245, 0.93),
    (0.25, 1.03),
    (0.295, 1.12),
    (0.30, 1.20),
    (0.27, 1.28),
    (0.315, 1.34),
    (0.325, 1.40),
    (0.27, 1.44),
    (0.0, 1.44),
]

COLLAR_Z_MIN = 0.70
COLLAR_Z_MAX = 0.87


def make_material(name, base_color, roughness, metallic=0.0):
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    bsdf = mat.node_tree.nodes["Principled BSDF"]
    bsdf.inputs["Base Color"].default_value = base_color
    bsdf.inputs["Roughness"].default_value = roughness
    bsdf.inputs["Metallic"].default_value = metallic
    return mat


def build_body(ivory, gold):
    verts = []
    ring_start = []
    ring_count = []
    for radius, z in PROFILE:
        if radius <= 0.0:
            ring_start.append(len(verts))
            ring_count.append(1)
            verts.append((0.0, 0.0, z))
        else:
            ring_start.append(len(verts))
            ring_count.append(SEGMENTS)
            for i in range(SEGMENTS):
                a = 2.0 * math.pi * i / SEGMENTS
                verts.append((radius * math.cos(a), radius * math.sin(a), z))

    # Faces carry their band's average z for material assignment.
    # Winding is chosen so normals point outward (verified against
    # a cylinder: bottom ring CCW seen from +Z, profile ascending).
    faces = []  # (index tuple, avg_z)
    for k in range(len(PROFILE) - 1):
        avg_z = 0.5 * (PROFILE[k][1] + PROFILE[k + 1][1])
        s0, c0 = ring_start[k], ring_count[k]
        s1, c1 = ring_start[k + 1], ring_count[k + 1]
        if c0 == 1 and c1 == SEGMENTS:
            # Bottom cap fan: normal faces -Z.
            for i in range(SEGMENTS):
                j = (i + 1) % SEGMENTS
                faces.append(((s0, s1 + j, s1 + i), avg_z))
        elif c0 == SEGMENTS and c1 == 1:
            # Top cap fan: normal faces +Z.
            for i in range(SEGMENTS):
                j = (i + 1) % SEGMENTS
                faces.append(((s0 + i, s0 + j, s1), avg_z))
        else:
            for i in range(SEGMENTS):
                j = (i + 1) % SEGMENTS
                faces.append(((s0 + i, s0 + j, s1 + j, s1 + i), avg_z))

    mesh = bpy.data.meshes.new("QueenBodyMesh")
    mesh.from_pydata(verts, [], [f[0] for f in faces])
    mesh.update()
    mesh.materials.append(ivory)
    mesh.materials.append(gold)
    for poly, (_idx, avg_z) in zip(mesh.polygons, faces):
        poly.use_smooth = True
        poly.material_index = 1 if COLLAR_Z_MIN <= avg_z <= COLLAR_Z_MAX else 0

    body = bpy.data.objects.new("QueenBody", mesh)
    bpy.context.scene.collection.objects.link(body)
    return body


def smooth_and_gold(obj, gold):
    obj.data.materials.append(gold)
    for poly in obj.data.polygons:
        poly.use_smooth = True


def build_crown(gold):
    crown_radius = 0.235
    for n in range(8):
        a = 2.0 * math.pi * n / 8
        x = crown_radius * math.cos(a)
        y = crown_radius * math.sin(a)
        bpy.ops.mesh.primitive_cone_add(
            radius1=0.018, radius2=0.006, depth=0.14,
            location=(x, y, 1.49))
        spike = bpy.context.active_object
        spike.name = "CrownSpike_%d" % (n + 1)
        smooth_and_gold(spike, gold)
        bpy.ops.mesh.primitive_uv_sphere_add(
            segments=24, ring_count=16, radius=0.055,
            location=(x, y, 1.52))
        ball = bpy.context.active_object
        ball.name = "CrownBall_%d" % (n + 1)
        smooth_and_gold(ball, gold)

    bpy.ops.mesh.primitive_cone_add(
        radius1=0.028, radius2=0.006, depth=0.16,
        location=(0.0, 0.0, 1.50))
    center_spike = bpy.context.active_object
    center_spike.name = "CrownSpike_Center"
    smooth_and_gold(center_spike, gold)

    bpy.ops.mesh.primitive_uv_sphere_add(
        segments=24, ring_count=16, radius=0.085,
        location=(0.0, 0.0, 1.62))
    orb = bpy.context.active_object
    orb.name = "CrownOrb"
    smooth_and_gold(orb, gold)


def main():
    ivory = make_material("Ivory", (0.93, 0.91, 0.87, 1.0), 0.28)
    gold = make_material("Gold", (0.80, 0.62, 0.20, 1.0), 0.32, metallic=0.85)
    build_body(ivory, gold)
    build_crown(gold)


main()
