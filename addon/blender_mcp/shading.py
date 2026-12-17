"""Materials, the world, and node trees of every kind."""

import math
import os

import bpy

from .jobs import ToolError
from .values import assign, assign_all, find, get, nearest, targets
from .values import color as to_color

# Short names for sockets of the Principled BSDF. Every socket also answers to its full
# name in lower case with underscores, for example subsurface_radius or coat_roughness.
ALIASES = {
    "color": "Base Color",
    "emission": "Emission Color",
    "transmission": "Transmission Weight",
    "subsurface": "Subsurface Weight",
    "specular": "Specular IOR Level",
    "coat": "Coat Weight",
    "sheen": "Sheen Weight",
}


def first_node(tree, kind):
    return next((node for node in tree.nodes if node.bl_idname == kind), None)


def set_socket(socket, value):
    prop = socket.bl_rna.properties.get("default_value")
    if prop is None:
        raise ToolError(f"the socket {socket.name!r} has no value of its own; link something to it")
    if prop.type == "FLOAT" and prop.is_array and isinstance(value, (int, float)):
        value = [value] * prop.array_length
    if socket.type == "RGBA" and not isinstance(value, str):
        value = to_color(value)
    assign(socket, "default_value", value)


def socket_named(sockets, key, node):
    """A socket by position, name, or name with underscores. Unused variants are skipped."""
    if str(key).isdigit() and int(key) < len(sockets):
        return sockets[int(key)]
    usable = [socket for socket in sockets if socket.enabled] or list(sockets)
    wanted = str(key).replace("_", " ").casefold()
    for match in (
        lambda socket: socket.name == key or socket.identifier == key,
        lambda socket: socket.name.casefold() == wanted,
    ):
        found = next(filter(match, usable), None)
        if found:
            return found
    names = [socket.name for socket in usable]
    choice = f"it has {', '.join(names)}, or use 0, 1, ..."
    raise ToolError(f"{node.name!r} has no socket {key!r}{nearest(key, names)}; {choice}")


def load_image(path):
    """An image by name, if this file has it already, or from disk."""
    if path in bpy.data.images:
        return bpy.data.images[path]
    path = os.path.abspath(bpy.path.abspath(path))
    if not os.path.isfile(path):
        raise ToolError(f"no image and no file at {path}")
    return bpy.data.images.load(path, check_existing=True)


def link_image(tree, socket, path, as_color):
    """Feed a socket from an image file; normal maps get the node they need."""
    node = tree.nodes.new("ShaderNodeTexImage")
    node.image = load_image(path)
    node.location = (socket.node.location.x - 600, socket.node.location.y - 280 * len(tree.links))
    if not as_color:
        node.image.colorspace_settings.name = "Non-Color"
    source = node.outputs["Color"]
    if socket.name == "Normal":
        bump = tree.nodes.new("ShaderNodeNormalMap")
        bump.location = (socket.node.location.x - 250, node.location.y)
        tree.links.new(source, bump.inputs["Color"])
        source = bump.outputs["Normal"]
    tree.links.new(source, socket)


def material_for(value):
    """A material, the name of one, or one described in place by the keys of the 'material' step."""
    if isinstance(value, bpy.types.Material):
        return value
    if isinstance(value, dict):
        return bpy.data.materials[material(None, **value)["name"]]
    return find(bpy.data.materials, value, "material")


def set_material(obj, material):
    slots = getattr(obj.data, "materials", None)
    if slots is None:
        raise ToolError(f"{obj.name!r} is a {obj.type} object and cannot have a material")
    found = material_for(material)
    if len(slots) == 0:
        slots.append(found)
    else:
        obj.material_slots[0].material = found


def material(run, name, inputs=None, target=None, **values):
    """Create a material or change it. Values are numbers, colours or {"image": path}."""
    found = bpy.data.materials.get(name)
    fresh = found is None
    if fresh:
        found = bpy.data.materials.new(name)
        found.use_nodes = True
    tree = found.node_tree
    shader = first_node(tree, "ShaderNodeBsdfPrincipled")
    if shader is None:
        raise ToolError(f"{name!r} has no Principled BSDF; change it with a 'nodes' step")
    try:
        for key, value in {**values, **(inputs or {})}.items():
            socket = socket_named(shader.inputs, ALIASES.get(key, key), shader)
            if isinstance(value, dict):
                if set(value) != {"image"}:
                    raise ToolError(f"{key}: give a value or {{'image': path}}")
                link_image(tree, socket, value["image"], socket.type == "RGBA")
                continue
            set_socket(socket, value)
            # Solid shading does not evaluate nodes; keep its colours in step.
            if socket.name == "Base Color":
                found.diffuse_color = socket.default_value
            elif socket.name in ("Metallic", "Roughness"):
                setattr(found, socket.name.lower(), value)
        if "emission" in values and "emission_strength" not in values:
            shader.inputs["Emission Strength"].default_value = 1.0
    except ToolError:
        if fresh:
            bpy.data.materials.remove(found)
        raise
    if target is not None:
        for obj in targets(target):
            set_material(obj, found)
            run.touched.append(obj)
    return {"name": found.name}


def stroke_material(name, ink):
    """A plain Grease Pencil material."""
    found = bpy.data.materials.get(name)
    if found is None:
        found = bpy.data.materials.new(name)
        bpy.data.materials.create_gpencil_data(found)
        found.grease_pencil.color = to_color(ink)
    return found


def world(run, color=None, strength=None, image=None, sky=False, rotation=0.0):
    """Light the scene from all around: a colour, an HDR image or a physical sky."""
    scene = bpy.context.scene
    if scene.world is None:
        scene.world = bpy.data.worlds.new("World")
        scene.world.use_nodes = True
    tree = scene.world.node_tree
    background = first_node(tree, "ShaderNodeBackground")
    if background is None:
        raise ToolError("the world has no Background node; change it with a 'nodes' step")
    socket = background.inputs["Color"]
    if color is not None or image or sky:
        for link in list(socket.links):
            tree.links.remove(link)
    if color is not None:
        set_socket(socket, color)
        scene.world.color = to_color(color, 3)
    if image or sky:
        source = tree.nodes.new("ShaderNodeTexEnvironment" if image else "ShaderNodeTexSky")
        if image:
            source.image = load_image(image)
        source.location = (background.location.x - 300, background.location.y)
        tree.links.new(source.outputs["Color"], socket)
        if image and rotation:
            place = tree.nodes.new("ShaderNodeTexCoord")
            turn = tree.nodes.new("ShaderNodeMapping")
            turn.inputs["Rotation"].default_value[2] = math.radians(rotation)
            tree.links.new(place.outputs["Generated"], turn.inputs["Vector"])
            tree.links.new(turn.outputs["Vector"], source.inputs["Vector"])
    if strength is not None:
        background.inputs["Strength"].default_value = strength
    return {"name": scene.world.name}


# --- node trees -------------------------------------------------------------------

TREE_KINDS = {
    "geometry": "GeometryNodeTree",
    "group": "ShaderNodeTree",
    "compositor": "CompositorNodeTree",
}


def group_tree(name, kind):
    """A node group by name; a missing one is created with the usual ends."""
    found = bpy.data.node_groups.get(name)
    if found is not None:
        return found
    found = bpy.data.node_groups.new(name, kind)
    if kind == "GeometryNodeTree":
        found.is_modifier = True
        found.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
        found.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    start = found.nodes.new("NodeGroupInput")
    end = found.nodes.new("NodeGroupOutput")
    start.location, end.location = (-400, 0), (600, 0)
    return found


def find_tree(where):
    """`where` is material:NAME, world, compositor, geometry:NAME, group:NAME or a data path."""
    kind, _, name = where.partition(":")
    if kind == "material":
        found = bpy.data.materials.get(name) or bpy.data.materials.new(name)
        found.use_nodes = True
        return found.node_tree
    if kind == "world":
        world(None)
        return bpy.context.scene.world.node_tree
    if kind == "compositor":
        scene = bpy.context.scene
        if scene.compositing_node_group is None:
            tree = group_tree(name or "Compositing", TREE_KINDS[kind])
            if not len(tree.interface.items_tree):
                tree.interface.new_socket("Image", in_out="OUTPUT", socket_type="NodeSocketColor")
            scene.compositing_node_group = tree
        return scene.compositing_node_group
    if kind in TREE_KINDS and name:
        return group_tree(name, TREE_KINDS[kind])
    found = get(where)
    if not isinstance(found, bpy.types.NodeTree):
        raise ToolError(
            f"{where!r} is not a node tree; use material:NAME, world, compositor, geometry:NAME, "
            "group:NAME or a path that ends at a node tree"
        )
    return found


PREFIXES = ("", "ShaderNode", "GeometryNode", "FunctionNode", "CompositorNode", "Node")


def new_node(tree, kind):
    """Create a node; the usual prefixes of its type may be left out."""
    for prefix in PREFIXES:
        if getattr(bpy.types, prefix + kind, None) is not None:
            try:
                return tree.nodes.new(prefix + kind)
            except RuntimeError:  # a node of another kind of tree
                continue
    names = [name for name in dir(bpy.types) if name.startswith(PREFIXES[1:])]
    raise ToolError(f"{tree.bl_idname} has no node type {kind!r}{nearest(kind, names)}")


def node_named(tree, name, made):
    found = made.get(name) or tree.nodes.get(name)
    if found is None:
        # Names may be translated or missing; types never are.
        kinds = [node for node in tree.nodes if node.bl_label == name or node.bl_idname.endswith(name)]
        found = kinds[0] if len(kinds) == 1 else None
    if found is None:
        raise ToolError(f"no node {name!r}{nearest(name, [*made, *tree.nodes.keys()])}")
    return found


def set_ramp(ramp, stops):
    """Colour ramp stops as [[position, colour], ...]."""
    while len(ramp.elements) > 1:
        ramp.elements.remove(ramp.elements[-1])
    for index, (position, value) in enumerate(stops):
        element = ramp.elements[0] if index == 0 else ramp.elements.new(position)
        element.position = position
        element.color = to_color(value)


def arrange(tree, nodes):
    """Place new nodes in columns, sources on the left, so that a person can read the graph."""
    column = {}

    def depth(node, trail=()):
        if node not in column:
            users = [link.to_node for out in node.outputs for link in out.links if link.to_node not in trail]
            column[node] = 1 + max((depth(user, (*trail, node)) for user in users), default=0)
        return column[node]

    rows = {}
    for node in nodes:
        place = depth(node)
        rows[place] = rows.get(place, 0) + 1
        node.location = (600 - 260 * place, 300 - 320 * (rows[place] - 1))


def nodes(run, tree, nodes=None, links=(), clear=False, remove=(), interface=(), target=None):
    """Build or change a whole node graph at once.

    nodes: {name: {"type": ..., "inputs": {...}, "ramp": [...], other properties}}; a name that
    exists is changed. links: ["a.Socket -> b.Socket", ...].
    """
    found = find_tree(tree)
    if clear:
        ends = {"NodeGroupInput", "NodeGroupOutput", "ShaderNodeOutputMaterial", "ShaderNodeOutputWorld"}
        for node in list(found.nodes):
            if node.bl_idname not in ends:
                found.nodes.remove(node)
    for name in remove:
        found.nodes.remove(node_named(found, name, {}))
    for socket in interface:
        kind = socket.get("type", "Float")
        made = found.interface.new_socket(
            socket["name"],
            in_out=socket.get("in_out", "INPUT").upper(),
            socket_type=kind if kind.startswith("NodeSocket") else f"NodeSocket{kind}",
        )
        assign_all(made, {key: socket[key] for key in socket.keys() - {"name", "type", "in_out"}})

    made, added = {}, []
    for name, settings in (nodes or {}).items():
        settings = dict(settings)
        kind = settings.pop("type", None)
        values, ramp = settings.pop("inputs", {}), settings.pop("ramp", None)
        if kind and found.nodes.get(name) is None:
            node = new_node(found, kind)
            node.name = node.label = name
            added.append(node)
        else:
            node = node_named(found, name, made)
        made[name] = node
        # Properties first: they decide which sockets exist.
        assign_all(node, settings)
        for key, value in values.items():
            set_socket(socket_named(node.inputs, key, node), value)
        if ramp:
            set_ramp(node.color_ramp, ramp)
    for link in links:
        ends = link.split("->") if isinstance(link, str) else link
        if len(ends) != 2:
            raise ToolError(f"a link is written 'node.Socket -> node.Socket', not {link!r}")
        (source, output), (goal, entry) = (map(str.strip, end.rsplit(".", 1)) for end in ends)
        source, goal = node_named(found, source, made), node_named(found, goal, made)
        found.links.new(
            socket_named(source.outputs, int(output) if output.isdigit() else output, source),
            socket_named(goal.inputs, int(entry) if entry.isdigit() else entry, goal),
        )
    arrange(found, added)
    bad = [f"{link.from_node.name} -> {link.to_node.name}" for link in found.links if not link.is_valid]
    if bad:
        raise ToolError(f"these links join sockets that do not fit: {', '.join(bad)}")
    if target is not None:
        use_tree(run, found, target)
    return {"tree": found.name, "nodes": [node.name for node in made.values()]}


def scatter(
    run,
    on,
    instance,
    count=None,
    density=10.0,
    distance=None,
    scale=(1.0, 1.0),
    spin=True,
    upright=False,
    slope=None,
    seed=0,
    name="Scatter",
):
    """Instances of an object or a collection all over a surface, as a geometry nodes modifier.

    `distance` keeps them apart, `slope` leaves out faces steeper than this many degrees.
    """
    surface = targets(on)[0]
    if count is not None:
        mesh = surface.evaluated_get(bpy.context.evaluated_depsgraph_get()).to_mesh()
        area = sum(polygon.area for polygon in mesh.polygons) if mesh else 0
        surface.evaluated_get(bpy.context.evaluated_depsgraph_get()).to_mesh_clear()
        if not area:
            raise ToolError(f"{surface.name!r} has no faces to put anything on")
        density = count / area
    if instance in bpy.data.collections and instance not in bpy.data.objects:
        source = {"type": "CollectionInfo", "inputs": {"Collection": instance, "Separate Children": True}}
        source["inputs"]["Reset Children"] = True
        output = "Instances"
    else:
        source = {"type": "ObjectInfo", "inputs": {"Object": targets(instance)[0].name, "As Instance": True}}
        output = "Geometry"
    points = {"type": "DistributePointsOnFaces", "inputs": {"Seed": seed}}
    if distance is None:
        points["inputs"]["Density"] = density
    else:
        points["distribute_method"] = "POISSON"
        points["inputs"] |= {"Distance Min": distance, "Density Max": density}
    low, high = scale if isinstance(scale, (list, tuple)) else (scale, scale)
    turn = {"type": "RandomValue", "data_type": "FLOAT_VECTOR"}
    turn["inputs"] = {"Min": [0, 0, 0], "Max": [0, 0, math.tau if spin else 0], "Seed": seed + 1}
    graph = {
        # The bare mesh, or what was scattered before would be covered as well.
        "Mesh": {"type": "SeparateComponents"},
        "Points": points,
        "Source": source,
        "Turn": turn,
        "Size": {"type": "RandomValue", "inputs": {"Min": low, "Max": high, "Seed": seed + 2}},
        "Place": {"type": "InstanceOnPoints", "inputs": {"Pick Instance": output == "Instances"}},
        "Join": {"type": "JoinGeometry"},
    }
    links = [
        "Group Input.Geometry -> Mesh.Geometry",
        "Mesh.Mesh -> Points.Mesh",
        "Points.Points -> Place.Points",
        f"Source.{output} -> Place.Instance",
        "Size.Value -> Place.Scale",
        "Place.Instances -> Join.Geometry",
        "Group Input.Geometry -> Join.Geometry",
        "Join.Geometry -> Group Output.Geometry",
    ]
    if upright:
        links.append("Turn.Value -> Place.Rotation")
    else:
        graph["Aligned"] = {"type": "RotateRotation", "rotation_space": "LOCAL"}
        links += [
            "Points.Rotation -> Aligned.Rotation",
            "Turn.Value -> Aligned.Rotate By",
            "Aligned.Rotation -> Place.Rotation",
        ]
    if slope is not None:
        graph["Normal"] = {"type": "InputNormal"}
        graph["Up"] = {"type": "VectorMath", "operation": "DOT_PRODUCT", "inputs": {1: [0, 0, 1]}}
        graph["Flat"] = {
            "type": "Compare",
            "operation": "GREATER_EQUAL",
            "inputs": {"B": math.cos(math.radians(slope))},
        }
        links += ["Normal.Normal -> Up.0", "Up.Value -> Flat.A", "Flat.Result -> Points.Selection"]
    nodes(run, f"geometry:{name}", graph, links, clear=True, target=on)
    modifier = next(
        found for found in surface.modifiers if getattr(found, "node_group", None) == find_tree(f"geometry:{name}")
    )
    modifier.show_viewport = False
    before = _instances_on(surface)
    modifier.show_viewport = True
    return {"name": surface.name, "modifier": modifier.name, "instances": _instances_on(surface) - before}


def _instances_on(obj):
    bpy.context.view_layer.update()
    evaluated = obj.evaluated_get(bpy.context.evaluated_depsgraph_get())
    geometry = evaluated.evaluated_geometry()  # owns the points, so it has to stay
    points = geometry.instances_pointcloud()
    return len(points.points) if points else 0


def use_tree(run, tree, target):
    """Give a geometry node group to objects as a modifier."""
    if tree.bl_idname != "GeometryNodeTree":
        raise ToolError("target is for geometry node groups; assign materials with 'material' or 'edit'")
    for obj in targets(target):
        if not any(getattr(found, "node_group", None) == tree for found in obj.modifiers):
            obj.modifiers.new(tree.name, "NODES").node_group = tree
        run.touched.append(obj)


def set_group_input(modifier, key, value):
    """Set an input of a geometry nodes modifier by the name that people see."""
    tree = getattr(modifier, "node_group", None)
    if tree is None:
        raise ToolError("inputs belong to a NODES modifier that has a node_group")
    sockets = {
        item.name: item for item in tree.interface.items_tree if item.item_type == "SOCKET" and item.in_out == "INPUT"
    }
    if key not in sockets:
        raise ToolError(f"{tree.name!r} has no input {key!r}{nearest(key, sockets)}")
    assign(getattr(modifier.properties.inputs, sockets[key].identifier), "value", value)
    modifier.id_data.update_tag()
