//! Argument schemas of the agent tools: a type, a description and (where there is a fixed set of
//! values) an enum for every property, and the check that holds each call to its schema, so a
//! typo or a value outside the set is an error that says what was meant instead of being ignored.

use serde_json::{json, Map, Value};

use super::R;

/// Views of `render`, `render_assembly`, `render_cam`, `simulate_cam` and `render_simulation`.
pub(super) const VIEWS: [&str; 15] = [
    "iso",
    "iso_front_right",
    "iso_front_left",
    "iso_back_right",
    "iso_back_left",
    "iso_front_right_below",
    "iso_front_left_below",
    "iso_back_right_below",
    "iso_back_left_below",
    "front",
    "back",
    "top",
    "bottom",
    "left",
    "right",
];

/// Feature kinds `add_feature` takes (every kind `Op::new_default` knows).
pub(super) const FEATURE_KINDS: [&str; 37] = [
    "extrude",
    "revolve",
    "sweep",
    "loft",
    "fillet",
    "chamfer",
    "shell",
    "hole",
    "draft",
    "thicken",
    "rib",
    "moveFace",
    "deleteFace",
    "helix",
    "plane",
    "linearPattern",
    "circularPattern",
    "curvePattern",
    "pointPattern",
    "mirror",
    "boolean",
    "split",
    "transform",
    "deleteBody",
    "sheetMetal",
    "heal",
    "custom",
    "derived",
    "flange",
    "tab",
    "convertSheet",
    "surfaceExtrude",
    "surfaceRevolve",
    "surfaceLoft",
    "fill",
    "offsetSurface",
    "knit",
];

/// Tools that change the active Part Studio: a call that leaves a feature failing reports
/// `ok: false` with `new_errors`, and `rollback: true` undoes it.
pub(crate) const MODELLING_TOOLS: [&str; 12] = [
    "set_variable",
    "create_sketch",
    "sketch_add",
    "sketch_constrain",
    "add_feature",
    "edit_feature",
    "delete_feature",
    "import_file",
    "scan_photos",
    "define_custom_feature",
    "set_part",
    "set_parts",
];

// ---------------------------------------------------------------- schema builders

fn t(ty: &str, desc: &str) -> Value {
    json!({"type": ty, "description": desc})
}

fn en(values: &[&str], desc: &str) -> Value {
    json!({"type": "string", "enum": values, "description": desc})
}

fn arr(items: Value, desc: &str) -> Value {
    json!({"type": "array", "items": items, "description": desc})
}

fn nums(n: usize, desc: &str) -> Value {
    json!({"type": "array", "items": {"type": "number"}, "minItems": n, "maxItems": n, "description": desc})
}

fn xyz(desc: &str) -> Value {
    nums(3, desc)
}

fn xy(desc: &str) -> Value {
    nums(2, desc)
}

fn body_id(desc: &str) -> Value {
    json!({"type": "array", "items": {"type": "integer", "minimum": 0}, "minItems": 2, "maxItems": 2, "description": desc})
}

fn obj(props: Value, req: &[&str], desc: &str) -> Value {
    json!({"type": "object", "properties": props, "required": req, "additionalProperties": false, "description": desc})
}

/// A size given as a number or an expression in document units.
fn size_expr(what: &str) -> Value {
    json!({"type": ["number", "string"], "description": format!("{what}: a number or an expression (may use variables)")})
}

/// The persistent name a face or edge ref carries once a feature stored it (as describe shows it).
fn topo_name() -> Value {
    arr(
        obj(json!({"feature": t("integer", "feature id"), "role": t("string", "face role"), "n": t("integer", "index")}), &["feature", "role"], "a face name"),
        "persistent name of the face, as describe shows a stored ref (optional; the point picks)",
    )
}

fn face_pick(desc: &str) -> Value {
    obj(
        json!({"kind": en(&["face"], "optional, as list_geometry gives it"), "point": xyz("a point on the face, mm"), "normal": xyz("the face's outward normal"), "name": topo_name()}),
        &["point"],
        desc,
    )
}

fn view() -> Value {
    en(&VIEWS, "standard or isometric view (iso = iso_front_right)")
}

fn width(default: u32) -> Value {
    json!({"type": "integer", "minimum": 64, "maximum": 4096, "description": format!("image width, px (default {default})")})
}

fn height(default: u32) -> Value {
    json!({"type": "integer", "minimum": 64, "maximum": 4096, "description": format!("image height, px (default {default})")})
}

fn out_path(what: &str) -> Value {
    t("string", &format!("{what}; relative paths are from the working directory, missing folders are created"))
}

fn materials() -> Vec<&'static str> {
    crate::doc::MATERIALS.iter().map(|m| m.0).collect()
}

fn fea_materials() -> Vec<&'static str> {
    std::iter::once("").chain(crate::fea::MATERIALS.iter().map(|m| m.0)).collect()
}

fn cam_keys<T: Copy>(all: &[T], key: fn(T) -> &'static str) -> Vec<&'static str> {
    all.iter().map(|k| key(*k)).collect()
}

/// A property for each serialized field of a CAM struct that the tool overlays onto it.
fn serde_fields<T: serde::Serialize>(v: &T, skip: &[&str], what: &str) -> Map<String, Value> {
    let mut out = Map::new();
    let Ok(Value::Object(m)) = serde_json::to_value(v) else { return out };
    for (k, x) in m {
        if skip.contains(&k.as_str()) {
            continue;
        }
        let ty = match &x {
            Value::Bool(_) => json!("boolean"),
            Value::Number(n) if n.is_f64() => json!("number"),
            Value::Number(_) => json!("integer"),
            Value::String(_) => json!("string"),
            Value::Null => json!(["number", "null"]),
            Value::Array(_) => json!("array"),
            Value::Object(_) => json!("object"),
        };
        let mut p = json!({"type": ty, "description": format!("{what} `{k}` (default {x})")});
        if let Value::Array(a) = &x {
            p["items"] = match a.first() {
                Some(Value::Number(_)) => json!({"type": "number"}),
                Some(Value::String(_)) => json!({"type": "string"}),
                _ => json!({"type": "number"}),
            };
        }
        out.insert(k, p);
    }
    out
}

// ---------------------------------------------------------------- property catalogue

/// The full schema of a property that several tools share.
fn common(prop: &str) -> Option<Value> {
    Some(match prop {
        "path" => out_path("file path"),
        "name" => t("string", "display name"),
        "studio" => json!({"type": "integer", "minimum": 0, "description": "Part Studio index (describe lists them); default the active one"}),
        "body" => body_id("part id [feature, index] as describe and list_geometry give it"),
        "bodies" => arr(body_id("[feature, index]"), "parts [[feature, index], …]; default every visible part"),
        "cam" => json!({"type": "integer", "minimum": 0, "description": "Manufacture tab index (from create_cam)"}),
        "assembly" => json!({"type": "integer", "minimum": 0, "description": "Assembly tab index (from create_assembly)"}),
        "drawing" => json!({"type": "integer", "minimum": 0, "description": "Drawing tab index (from create_drawing)"}),
        "simulation" => json!({"type": "integer", "minimum": 0, "description": "Simulation tab index (from create_simulation)"}),
        "sketch_id" => json!({"type": "integer", "minimum": 1, "description": "the sketch's feature id (from create_sketch)"}),
        "view" => view(),
        "direction" => xyz("view direction from the part towards the camera (front is [0,-1,0]); overrides view"),
        "width" => width(800),
        "height" => height(600),
        "render" => t("boolean", "also return a PNG"),
        "rollback" => t("boolean", "undo the whole call when it leaves a feature failing (default false: the failing feature stays, and the result has ok:false and new_errors)"),
        "post" => en(&cam_keys(&crate::cam::POSTS, |p| p.0), "G-code dialect"),
        "delete" => t("boolean", "delete it instead"),
        "hidden" => t("boolean", "hide it"),
        "fixed" => t("boolean", "fixed in place (mates move the other instances)"),
        "position" => xyz("position [x, y, z], mm"),
        "rotate" => obj(json!({"axis": xyz("rotation axis"), "angle": t("number", "degrees")}), &["axis", "angle"], "rotation about an axis through the origin"),
        "field" => en(&["stress", "max_principal", "min_principal", "displacement", "safety", "speed", "pressure", "vx", "vy", "vz"], "colour map: von Mises stress (default), max or min principal stress, displacement, or factor of safety; flow studies: speed (default), pressure, or a velocity component vx, vy, vz"),
        "mode" => json!({"type": "integer", "minimum": 1, "description": "modal: which mode, 1-based"}),
        "time" => t("number", "transient: time, s (default the moment of largest displacement)"),
        "deform" => t("number", "deformation scale × the automatic exaggeration (0 = undeformed)"),
        "analysis" => en(&["static", "modal", "transient", "flow"], "static: deflection and stress; modal: natural frequencies; transient: response over time; flow: air or water flowing through or round the parts (CFD)"),
        "material" => t("string", "material name"),
        "kind" => t("string", "kind"),
        "id" => json!({"type": "integer", "minimum": 0, "description": "id"}),
        _ => return None,
    })
}

/// The schema of one tool's property, where it differs from the shared one.
fn specific(tool: &str, prop: &str) -> Option<Value> {
    let fields = |props: Value, req: &[&str], desc: &str| obj(props, req, desc);
    Some(match (tool, prop) {
        ("new_document", "units") => en(&["mm", "cm", "m", "in", "ft"], "document units (default mm)"),
        ("open_document", "path") => t("string", "the .json document to open"),
        ("open_document", "remote") => t("string", "instead of path: a document on the paired computer, by its path there, '<project>/<file>.json' or its id"),
        ("save_document", "overwrite_remote") => t("boolean", "send a remote document's working copy back even if it changed over there since it was opened (drops those changes)"),
        ("save_document", "path") => out_path("where to save the .json document (default where it was opened or last saved)"),
        ("set_variable", "name") => t("string", "variable name: a letter or _, then letters, digits or _"),
        ("set_variable", "expr") => json!({"type": ["string", "number"], "description": "value: a number or an expression of earlier variables, e.g. '40', 'w / 2', '1 in'"}),
        ("create_sketch", "plane") => json!({"oneOf": [
            en(&["top", "front", "right", "xy", "xz", "yz"], "an origin plane"),
            json!({"type": "object", "description": "a planar face ref {kind:'face', point, normal} from list_geometry, or {kind:'feature_plane', feature: id}", "properties": {"kind": en(&["face", "feature_plane", "origin_plane"], "ref kind"), "point": xyz("point on the face"), "normal": xyz("face normal"), "feature": t("integer", "plane feature id"), "plane": en(&["Top", "Front", "Right"], "origin plane"), "name": topo_name()}, "required": ["kind"], "additionalProperties": false})
        ], "description": "the sketch plane (default top)"}),
        ("create_sketch", "name") => t("string", "sketch name (default Sketch N)"),
        ("sketch_add", "items") => arr(
            json!({"type": "object", "description": "one item; the keys it takes depend on type (see the tool description)", "required": ["type"], "additionalProperties": false, "properties": {
                "type": en(&["point", "line", "polyline", "rect", "center_rect", "circle", "arc", "ellipse", "elliptical_arc", "spline", "polygon", "text"], "item type"),
                "construction": t("boolean", "construction geometry (not part of regions)"),
                "at": xy("point / text anchor [x, y]"), "from": xy("line start"), "to": xy("line end"),
                "points": arr(xy("[x, y]"), "polyline or spline points"), "closed": t("boolean", "close the polyline or spline"),
                "corner1": xy("rect corner"), "corner2": xy("opposite rect corner"), "center": xy("centre [x, y]"), "corner": xy("center_rect corner"),
                "radius": json!({"type": "number", "exclusiveMinimum": 0, "description": "circle / polygon radius, mm"}),
                "start": xy("arc start (counter-clockwise from start to end)"), "end": xy("arc end"),
                "major_end": xy("end of the ellipse's major axis"), "minor_radius": json!({"type": "number", "exclusiveMinimum": 0, "description": "ellipse minor radius"}),
                "start_angle": t("number", "elliptical arc start, degrees from the major axis"), "end_angle": t("number", "elliptical arc end, degrees"),
                "sides": json!({"type": "integer", "minimum": 3, "description": "polygon sides (default 6)"}),
                "text": t("string", "text to write"), "height": json!({"type": "number", "exclusiveMinimum": 0, "description": "text height, mm"}),
                "dims": json!({"oneOf": [
                    t("boolean", "true: dimension the item's sizes as drawn"),
                    json!({"type": "object", "additionalProperties": false, "description": "an expression per size, which also resizes the item", "properties": {
                        "length": size_expr("line length"), "width": size_expr("rect width"), "height": size_expr("rect height"),
                        "diameter": size_expr("circle diameter"), "radius": size_expr("circle or arc radius"),
                        "lengths": json!({"type": "array", "items": {"type": ["number", "string", "null"]}, "description": "polyline side lengths in order (null skips one)"})
                    }})
                ], "description": "driving dimensions, editable in the editor: line {length}, rect/center_rect {width, height}, circle {diameter or radius}, arc {radius}, polyline {lengths}"})
            }}),
            "items to add",
        ),
        ("sketch_constrain", "constraints") => arr(
            json!({"type": "object", "required": ["type"], "additionalProperties": false, "description": "one constraint by point and curve ids (see the tool description)", "properties": {
                "type": en(&["coincident", "point_on_line", "point_on_circle", "horizontal", "vertical", "horizontal_pts", "vertical_pts", "parallel", "perpendicular", "tangent", "equal", "midpoint", "symmetric", "fix", "distance", "axis_distance", "point_line_distance", "length", "radius", "diameter", "radial_distance", "angle", "equal_distance"], "constraint type"),
                "a": t("integer", "first point or curve id"), "b": t("integer", "second point or curve id"), "p": t("integer", "point id"), "l": t("integer", "line id"), "c": t("integer", "circle or arc id"),
                "q": t("integer", "equal_distance: second point id"), "m": t("integer", "equal_distance: second line id"),
                "driven": t("boolean", "dimensions: a reference that measures and drives nothing"),
                "x": t("number", "fix: x, mm"), "y": t("number", "fix: y, mm"), "axis": json!({"type": "integer", "enum": [0, 1], "description": "axis_distance: 0 horizontal, 1 vertical"}),
                "inner": t("boolean", "tangent: internal tangency of circles"),
                "value": json!({"type": ["number", "string"], "description": "dimension value or expression (lengths in document units, angles in degrees)"}),
                "dim": json!({"type": "object", "description": "dimension in the document format {expr, offset}", "properties": {"expr": t("string", "expression"), "offset": xy("label offset"), "driven": t("boolean", "reference dimension")}, "additionalProperties": false})
            }}),
            "constraints to add",
        ),
        ("add_feature", "kind") => en(&FEATURE_KINDS, "feature kind; feature_defaults lists each kind's params and defaults"),
        ("add_feature", "params") => {
            json!({"type": "object", "additionalProperties": true, "description": "params overriding the kind's defaults (feature_defaults shows them); unknown names are rejected"})
        }
        ("add_feature", "name") => t("string", "feature name (default Kind N)"),
        ("edit_feature", "id") => json!({"type": "integer", "minimum": 1, "description": "feature id"}),
        ("edit_feature", "params") => json!({"type": "object", "additionalProperties": true, "description": "params to change (as in add_feature)"}),
        ("set_rollback", "at") => json!({"type": ["integer", "null"], "minimum": 0, "description": "how many features to build, from the top of the tree; null builds them all"}),
        ("edit_feature", "suppressed") => t("boolean", "suppress or unsuppress the feature"),
        ("delete_feature", "id") => json!({"type": "integer", "minimum": 1, "description": "feature id"}),
        ("feature_defaults", "kind") => en(&FEATURE_KINDS, "a feature kind; leave out to list the kinds"),
        ("scan_photos", "photos") => t("string", "folder of photos (JPEG, PNG, TIFF), e.g. a capture-app session ~/scans/<date>-<name>"),
        ("scan_photos", "method") => en(&["auto", "colmap", "openmvs", "sparse"], "dense surface: COLMAP on an NVIDIA GPU, OpenMVS on the CPU, or the rough sparse points (default auto: the best installed)"),
        ("scan_photos", "quality") => en(&["fast", "normal", "high"], "detail and time (default normal)"),
        ("scan_photos", "gpu") => t("boolean", "use the GPU for features and matching when COLMAP has CUDA (default true)"),
        ("scan_photos", "glomap") => t("boolean", "solve all cameras at once (COLMAP 4 global_mapper, or GLOMAP) when available: often 10x faster (default true)"),
        ("scan_photos", "level") => t("boolean", "stand the part on XY from the table plane (default true)"),
        ("scan_photos", "remove_table") => t("boolean", "cut the table and loose bits away (default true)"),
        ("scan_photos", "triangles") => json!({"type": "integer", "minimum": 0, "description": "thin the mesh to about this many triangles, 0 keeps all (default 40000)"}),
        ("scan_photos", "scale") => json!({"oneOf": [
            json!({"type": "number", "exclusiveMinimum": 0, "description": "mm per reconstruction unit"}),
            json!({"type": "object", "description": "a reference block beside the part", "properties": {"reference": json!({"type": "array", "items": {"type": "number"}, "description": "its sizes in mm [a, b, c], or [d] for a ball"})}, "required": ["reference"], "additionalProperties": false}),
            json!({"type": "object", "description": "two marks on an undistorted photo", "properties": {"photo": t("string", "photo file name"), "a": xy("first mark, pixels"), "b": xy("second mark, pixels"), "mm": t("number", "distance between the marks, mm")}, "required": ["photo", "a", "b", "mm"], "additionalProperties": false})
        ], "description": "how to scale the mesh (default: the capture session's reference block, else unscaled)"}),
        ("scan_photos", "dense_size") => json!({"type": "integer", "minimum": 400, "maximum": 10000, "description": "longest side of the photos the depth maps are made from, in pixels (default from quality: fast 1200, normal 2000, high 3200); the dense step's time grows with its square"}),
        ("scan_photos", "name") => t("string", "feature name (default Scan <folder>)"),
        ("import_file", "path") => t("string", "file to import (.step, .stp, .x_t Parasolid, .iges, .igs, .stl, .obj, .dxf, .svg); relative paths are also looked for next to a `run` script"),
        ("import_file", "scale") => json!({"type": ["number", "string"], "exclusiveMinimum": 0, "description": "scale factor, e.g. 25.4 for a file in inches (default 1)"}),
        ("import_file", "merge_faces") => t("boolean", "meshes: join coplanar triangles into flat faces (default true)"),
        ("import_file", "name") => t("string", "feature (or new sketch) name; default the file name"),
        ("import_file", "sketch_id") => json!({"type": "integer", "minimum": 1, "description": "DXF/SVG: add to this sketch (default a new one)"}),
        ("import_file", "plane") => specific("create_sketch", "plane").unwrap(),
        ("import_file", "at") => xy("DXF/SVG: offset [x, y] in the sketch, mm"),
        ("printability", "overhang") => json!({"type": "number", "minimum": 0, "maximum": 90, "description": "overhang limit, degrees from vertical (default 45)"}),
        ("printability", "min_wall") => json!({"type": "number", "exclusiveMinimum": 0, "description": "thinnest printable wall, mm (default 0.8)"}),
        ("send_to_slicer", "tolerance") => json!({"type": "number", "exclusiveMinimum": 0, "description": "STL tolerance, mm (default the app's setting, 0.01)"}),
        ("send_to_slicer", "name") => t("string", "job name, used for the file names (default the document's)"),
        ("send_to_slicer", "printer") => t("string", "printer preset (default SimpleCore; `orca-slice --list` lists them)"),
        ("send_to_slicer", "process") => t("string", "process preset, e.g. \"SimpleCore Parts 0.25\" (default the app's setting, else SimpleCore Parts 0.2)"),
        ("send_to_slicer", "filament") => json!({"type": ["string", "array"], "items": {"type": "string"}, "description": "filament preset, or one per extruder (default the app's setting, else SimpleCore ABS Sunlu)"}),
        ("send_to_slicer", "lane") => json!({"type": "integer", "minimum": 1, "maximum": 9, "description": "Trad Rack lane 1-9 for a single-colour print"}),
        ("send_to_slicer", "support") => json!({"type": "string", "enum": ["off", "normal", "tree"], "description": "supports (default the process preset's)"}),
        ("send_to_slicer", "set") => json!({"type": "array", "items": {"type": "string"}, "description": "process overrides as key=value, e.g. wall_loops=4"}),
        ("send_to_slicer", "output") => t("string", "G-code file (.gcode) or folder (default <temp>/rcad-slices/<name>.gcode)"),
        ("set_part" | "set_parts", "color") => {
            json!({"oneOf": [json!({"type": "string", "description": "#rrggbb"}), json!({"type": "array", "items": {"type": "integer", "minimum": 0, "maximum": 255}, "minItems": 3, "maxItems": 3, "description": "[r, g, b]"})], "description": "display colour"})
        }
        ("set_part" | "set_parts", "material") => en(&materials(), "material (gives mass in the BOM and mass_properties)"),
        ("set_part" | "set_parts", "finish") => en(&["default", "matte", "satin", "glossy", "metal", "glass", ""], "surface finish"),
        ("set_part" | "set_parts", "name") => t("string", "part name (shown by describe, the BOM and exports)"),
        ("set_part" | "set_parts" | "stock_size", "stock") => obj(
            json!({
                "shape": en(&["auto", "plate", "round"], "auto: whichever stock wastes least; plate: plate, flat or square bar; round: round bar"),
                "standard": en(&["auto", "metric", "imperial", "box"], "round up to standard stock sizes (auto: imperial when the document is in inches), or box: just the bounding box plus the allowances"),
                "side": json!({"type": "number", "minimum": 0, "description": "allowance on each side of the width and length, mm (default 1)"}),
                "face": json!({"type": "number", "minimum": 0, "description": "allowance on each face of the thickness, mm (default 0.5; 0 uses the plate as it comes)"}),
                "custom": t("string", "the stock really used, shown in the BOM instead of the suggestion (\"\" for the suggestion)"),
            }),
            &[],
            "how the raw stock is worked out",
        ),
        ("batch", "calls") => arr(
            json!({"type": "object", "properties": {"tool": t("string", "the tool's name"), "args": {"type": "object", "additionalProperties": true, "description": "its arguments"}}, "required": ["tool"], "description": "one call"}),
            "the calls in order, each {tool, args} as a tools/call would give them",
        ),
        ("batch", "parts") => t("boolean", "false: leave the parts list out of the results (part_count instead); default true"),
        ("set_parts", "parts") => arr(
            obj(
                json!({"body": common("body").unwrap(), "name": t("string", "part name"), "color": specific("set_part", "color").unwrap(), "material": specific("set_part", "material").unwrap(), "finish": specific("set_part", "finish").unwrap(), "hidden": t("boolean", "hide the part"), "stock": specific("set_part", "stock").unwrap()}),
                &["body"],
                "one part's settings",
            ),
            "the parts to set",
        ),
        ("add_decal", "image") => t("string", "PNG or JPEG file"),
        ("add_decal", "face") => face_pick("a planar face ref; the image is centred on its point"),
        ("add_decal", "width") => json!({"type": "number", "exclusiveMinimum": 0, "description": "width, mm (default 20)"}),
        ("add_decal", "angle") => t("number", "turn about the face normal, degrees"),
        ("list_geometry", "type") => en(&["all", "faces", "edges"], "what to list (default all)"),
        ("list_geometry", "body") => body_id("only this part [feature, index]"),
        ("list_geometry", "box") => {
            json!({"type": "array", "items": xyz("corner"), "minItems": 2, "maxItems": 2, "description": "only refs whose point is inside [[xmin,ymin,zmin],[xmax,ymax,zmax]]"})
        }
        ("list_geometry", "normal") => xyz("only faces facing this way"),
        ("list_geometry", "planar") => t("boolean", "only planar (true) or curved (false) faces"),
        ("render", "sketches") => en(&["unused", "all", "none"], "which sketches to draw (default unused: those no feature consumed)"),
        ("render" | "render_assembly" | "render_cam" | "render_drawing" | "render_simulation" | "simulate_cam", "path") => out_path("also save the PNG here"),
        ("export", "format") => en(&["step", "iges", "stl", "obj"], "file format"),
        ("export", "path") => out_path("output file"),
        ("export", "ascii") => t("boolean", "STL: text instead of binary"),
        ("export", "assembly") => t("integer", "export this assembly (STEP) instead of the Part Studio"),
        ("export", "single_body") => t("boolean", "assembly: fuse every part into one solid body"),
        ("export_drawing", "format") => en(&["pdf", "svg", "dxf", "png"], "format (default from the path's extension)"),
        ("export_drawing", "path") => out_path("output file"),
        ("export_drawing", "sheet") => {
            json!({"oneOf": [en(&["A4", "A3", "A2", "A1", "Letter", "Tabloid"], "quick sheet size (without drawing; default A3)"), json!({"type": "integer", "minimum": 1, "description": "with drawing: sheet number for svg, dxf and png"})], "description": "sheet size, or with drawing the sheet number"})
        }
        ("export_drawing", "scale") => json!({"type": "number", "exclusiveMinimum": 0, "description": "quick sheet: view scale (default fits the sheet)"}),
        ("export_drawing", "title") => t("string", "quick sheet: title"),
        ("export_drawing" | "render_drawing", "width") => json!({"type": "integer", "minimum": 200, "maximum": 6000, "description": "png width, px (default 1600)"}),
        ("render_drawing", "sheet") => json!({"type": "integer", "minimum": 1, "description": "sheet number (default 1)"}),
        ("define_custom_feature", "name") => t("string", "feature type name (use it as params.name in add_feature kind custom)"),
        ("define_custom_feature", "params") => arr(
            obj(
                json!({"name": t("string", "parameter (a script variable)"), "kind": en(&["length", "angle", "number", "count", "bool"], "parameter kind (default length)"), "default": json!({"type": ["number", "string", "boolean"], "description": "default value or expression"})}),
                &["name"],
                "one parameter",
            ),
            "parameters",
        ),
        ("define_custom_feature", "selection") => en(&["", "points", "faces"], "what the feature takes as refs"),
        ("define_custom_feature", "source") => t("string", "Rhai source; its syntax is checked now"),
        ("new_part_studio", "name") => t("string", "name (default Part Studio N)"),
        ("switch_part_studio", "index") => json!({"type": "integer", "minimum": 0, "description": "Part Studio index"}),
        ("assembly_insert", "sub_assembly") => json!({"type": "integer", "minimum": 0, "description": "insert this assembly as a rigid sub-assembly instead of a part"}),
        ("assembly_insert", "body") => body_id("the part [feature, index] (default the studio's first part)"),
        ("assembly_mate" | "assembly_relation", "kind") => {
            if tool == "assembly_mate" {
                en(&["fastened", "revolute", "slider", "cylindrical", "planar", "ball"], "mate kind")
            } else {
                en(&["gear", "rack", "screw", "belt"], "relation kind")
            }
        }
        ("assembly_mate", "a" | "b") => obj(
            json!({"instance": t("integer", "instance id"), "face": xyz("a point on a face, in the part's own coordinates"), "edge": xyz("a point on an edge"), "origin": xyz("explicit connector origin"), "z": xyz("explicit connector Z axis"), "x": xyz("explicit connector X axis")}),
            &["instance"],
            "one side of the mate: instance plus face, edge or origin+z",
        ),
        ("assembly_mate", "flip") => t("boolean", "align the Z axes instead of opposing them"),
        ("assembly_mate", "offset") => t("number", "offset along Z, mm"),
        ("assembly_mate", "offset_x") => t("number", "offset along X, mm"),
        ("assembly_mate", "offset_y") => t("number", "offset along Y, mm"),
        ("assembly_mate", "rotation") => t("number", "rotation about Z, degrees"),
        ("assembly_mate", "limits") => xy("[min, max] of the free motion (mm or degrees)"),
        ("assembly_move", "instance") => t("integer", "instance id"),
        ("assembly_relation", "mate_a") => t("integer", "driving mate id"),
        ("assembly_relation", "mate_b") => t("integer", "driven mate id"),
        ("assembly_relation", "mate_c") => t("integer", "belt: a second slider the belt moves (CoreXY: the other axis)"),
        ("assembly_relation", "reverse_c") => t("boolean", "belt: the second slider counts negative (travel b − travel c)"),
        ("assembly_relation", "ratio") => t("number", "gear ratio, rack or belt pulley pitch radius (mm), or screw pitch (mm/turn)"),
        ("assembly_relation", "reverse") => t("boolean", "reverse the direction"),
        ("assembly_explode", "steps") => arr(
            obj(
                json!({"instances": arr(t("integer", "instance id"), "instances to move"), "direction": xyz("direction"), "distance": t("number", "mm (default 50)")}),
                &["instances"],
                "one explode step",
            ),
            "explode steps, applied in order",
        ),
        ("assembly_group", "instances") => arr(t("integer", "instance id"), "instances to group (two or more)"),
        ("assembly_group", "remove") => arr(t("integer", "instance id"), "instances to take out of their groups"),
        ("assembly_group", "ungroup") => t("integer", "group id to dissolve"),
        ("assembly_group", "name") => t("string", "group name (default Group N)"),
        ("assembly_info", "interference") => t("boolean", "also list overlapping instances with their overlap volume"),
        ("export_web", "inline") => t("boolean", "one self-contained page (default true); false writes .json and .bin beside it"),
        ("note", "action") => en(&["add", "edit", "delete"], "add a note, change one's text, or remove one"),
        ("note", "at") => xyz("add: a point on the face, mm (from a pick or list_geometry)"),
        ("note", "normal") => xyz("add: the face's outward normal there (default +Z)"),
        ("note", "text") => t("string", "the note (edit with empty text deletes it)"),
        ("export_web", "max_triangles") => json!({"type": "integer", "minimum": 1000, "description": "thin the meshes to about this many triangles in all (curved and imported detail first; sharp edges stay), for phones and big assemblies"}),
        ("export_web", "assembly") => json!({"type": "integer", "minimum": 0, "description": "the assembly to show (default: the parts of a Part Studio)"}),
        ("render_assembly", "fit_box") => json!({"type": "array", "items": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3}, "minItems": 2, "maxItems": 2, "description": "[[x, y, z], [x, y, z]] mm: frame this box instead of the whole assembly (a close-up)"}),
        ("render_assembly", "explode") => json!({"type": "number", "minimum": 0, "maximum": 1, "description": "0..1 through the explode steps"}),
        ("create_drawing", "sheet") => en(&["A4", "A3", "A2", "A1", "Letter", "Tabloid"], "sheet size (default A3)"),
        ("create_drawing", "standard_views") => t("boolean", "add front, top, right and iso views (default true)"),
        ("drawing_add", "items") => arr(
            json!({"type": "object", "required": ["type"], "additionalProperties": false, "description": "one item; the keys it takes depend on type (see the tool description)", "properties": {
                "type": en(&["view", "section", "detail", "dimension", "auto_dimensions", "title", "note", "gdt", "datum", "bom", "sheet"], "item type"),
                "sheet": json!({"type": "integer", "minimum": 1, "description": "sheet number"}), "view": t("integer", "view id"), "studio": t("integer", "Part Studio index"),
                "body": body_id("view: one part of the studio (default all)"), "assembly": t("integer", "view: an assembly's instances at their poses; bom: assembly index"),
                "balloons": t("boolean", "assembly views: item balloons"), "parent": t("integer", "view: the parent view id"),
                "dir": t("string", "view direction: front|top|right|back|bottom|left|iso|section:front|section:top|section:right"),
                "through": xyz("section view: a model point the cut goes through"), "cut": t("number", "section view: cut offset, mm from the model centre"),
                "at": xy("section: a view point the cutting line goes through"), "line": en(&["horizontal", "vertical"], "section: cutting line direction"),
                "position": xy("sheet position, mm from the bottom-left"), "scale": t("number", "view scale"), "hidden_lines": t("boolean", "draw hidden lines"),
                "letter": t("string", "section, detail or datum letter"),
                "center": xy("view coordinates"), "radius": t("number", "mm"), "kind": t("string", "dimension kind (horizontal|vertical|aligned|radius|diameter|angle) or GD&T kind"),
                "a": xy("view coordinates"), "b": xy("view coordinates"), "line2": json!({"type": "array", "items": xy("[x, y]"), "minItems": 2, "maxItems": 2, "description": "angle: second line"}),
                "offset": t("number", "dimension line offset, mm"), "prefix": t("string", "dimension prefix, e.g. '4× '"), "suffix": t("string", "dimension suffix"),
                "tolerance": json!({"oneOf": [
                    t("string", "GD&T tolerance like 'Ø0.1', or the title block's general tolerance"),
                    t("number", "dimension: ± value"),
                    obj(json!({"plus": t("number", "upper deviation"), "minus": t("number", "lower deviation"), "upper": t("number", "same as plus"), "lower": t("number", "same as minus"), "limits": t("boolean", "show limit sizes")}), &[], "dimension: deviations")
                ], "description": "tolerance"}),
                "text": t("string", "note text"), "datums": t("string", "GD&T datums, e.g. 'A B'"), "leader": xy("leader end, sheet mm"),
                "part": t("string", "title block: part name"), "part_no": t("string", "title block: part number"), "material": t("string", "title block: material"), "stock": t("string", "title block: raw stock under the material (default the part's stock size; none leaves it out)"),
                "revision": t("string", "title block: revision"), "date": t("string", "title block: date"), "drawn_by": t("string", "title block: drawn by"),
                "projection": en(&["first", "third"], "title block: projection angle"), "decimals": json!({"type": ["integer", "null"], "minimum": 0, "maximum": 6, "description": "title: decimals shown on dimensions (null = automatic)"}),
                "name": t("string", "title: the drawing's name")
            }}),
            "items to add",
        ),
        ("create_cam" | "edit_cam", "orient") => en(&crate::cam::ORIENTS, "the part side that faces the spindle"),
        ("create_cam" | "edit_cam", "origin") => en(&cam_keys(&crate::cam::Origin::ALL, crate::cam::Origin::key), "work zero"),
        ("create_cam" | "edit_cam", "tilt") => xy("3+2 tilt [about X, about Y], degrees"),
        ("create_cam" | "edit_cam", "axis") => xyz("part direction to point at the spindle (instead of orient and tilt)"),
        ("create_cam" | "edit_cam", "stock") => fields(
            json!({"side": t("number", "margin around the part, mm"), "top": t("number", "margin above, mm"), "bottom": t("number", "margin below, mm"), "size": json!({"type": ["array", "null"], "items": {"type": "number"}, "minItems": 3, "maxItems": 3, "description": "fixed size [x, y, z] instead of margins"}), "material": t("string", "stock material (Aluminium, Brass, Mild steel, Stainless steel, Plastic, Hardwood, Softwood / MDF, Foam)"), "standard_size": t("boolean", "set size to the smallest standard plate or bar the part fits in, with the part's stock allowances (set_part stock), faced evenly top and bottom")}),
            &[],
            "stock margins or size, and material",
        ),
        ("create_cam" | "edit_cam" | "plan_part_job", "machine") => json!({"oneOf": [
            en(&crate::cam::MACHINES.iter().map(|m| m.0).collect::<Vec<_>>(), "a machine preset"),
            obj(json!({"name": t("string", "name"), "travel": xyz("travel x, y, z, mm"), "max_feed": t("number", "mm/min: no cutting move faster"), "link_feed": t("number", "mm/min for G1 moves that cut nothing (links through cleared ground, stay-down links, moves in air), found by simulating the setup; plunges, ramps and the last mm before a cut keep their feeds (0: max_feed)"), "rapid_z": t("number", "mm/min of G0 along Z, for the time estimates (rapid_rate is X/Y)"), "tool_changer": t("boolean", "automatic tool changer"), "spin_up": json!({"type": "number", "minimum": 0, "description": "seconds to wait after M3 (default 5)"}), "model": t("string", "machine model from cam_machine (empty: none)"), "spindle_power": t("number", "spindle's rated electrical input power, W (0: not known, 1500 assumed)"), "spindle_efficiency": t("number", "share of the input power at the shaft (default 0.78)"), "spindle_rated_rpm": t("number", "speed the rated power is at; below it the torque is constant (0: 24000)"), "max_cut_force": t("number", "most sideways force the machine takes at the tool, N (0: 700 assumed)"), "chip_clearing": t("string", "flood-low (default), flood, air or none"), "holder_stiffness": t("number", "holder and spindle stiffness at the tool, N/mm (20000 assumed)"), "tool_damping": t("number", "damping ratio of the tool's mode (0.03)"), "chatter_scale": t("number", "chatter margin scale (0: the built-in 0.078); import_cutlog sets it"), "spindle_rated_slip": t("number", "spindle speed droop at rated load (0.04)"), "spindle_never_exceed": t("number", "share of the spindle's power (power x efficiency: best its measured stall) no cut may exceed: a problem past it (default 1)"), "spindle_caution": t("number", "share past which a cut is a caution (default 0.85 x never_exceed)"), "spindle_low_rpm": t("number", "speed at which the pull-out torque has fallen to spindle_low_torque (0: constant torque under the rated speed)"), "spindle_low_torque": t("number", "share of the rated torque the spindle still has at spindle_low_rpm"), "spindle_above_rated": t("number", "over spindle_rated_rpm the power falls as (rated / rpm) to this power (0: constant; a VFD at its voltage ceiling: 1 in theory, the DMC2 0.76)"), "max_chamfer_cut": t("number", "widest chamfer (mm, as an op's chamfer width) a chamfer mill, V-bit or spot drill may take in one pass in chamfer and deburr ops; the simulation reports a pass over it as a chamfer_overload problem (default 0.75, 0: no check)")}), &[], "a machine")
        ], "description": "the machine (preset name or limits)"}),
        ("create_cam" | "edit_cam", "fixtures") => arr(
            obj(json!({"name": t("string", "name"), "min": xyz("box min, work coordinates"), "max": xyz("box max")}), &[], "a clamp or jaw box"),
            "boxes the toolpaths lift over (replaces the list)",
        ),
        ("create_cam" | "edit_cam", "probe") => obj(
            json!({"mode": en(&["off", "plate", "setter"], "probing mode"), "plate_at": xyz("touch plate position, work coordinates"), "plate_thickness": t("number", "mm"), "setter": xyz("tool setter, machine coordinates"), "travel": t("number", "probe distance, mm"), "fast": t("number", "mm/min"), "slow": t("number", "mm/min"), "z_reference": t("string", "rcnc: the Z reference every tool is zeroed on, e.g. Vise (the work zero's Z must be that surface: origin stock_bottom_center / part_bottom_center); empty: Z from probing the stock top")}),
            &[],
            "tool measuring after each tool change",
        ),
        ("create_cam" | "edit_cam", "post_text") => obj(
            json!({"header": t("string", "G-code at the start"), "tool_change": t("string", "replaces the standard tool change"), "footer": t("string", "G-code at the end")}),
            &[],
            "your own G-code lines",
        ),
        ("create_cam" | "edit_cam", "vise") => json!({"oneOf": [
            json!({"type": "null", "description": "not held in a vise station (its jaw and shim fixtures go)"}),
            obj(
                json!({
                    "station": t("string", "the machine model's vise station (cam_machine vise), e.g. left"),
                    "width": json!({"type": "number", "exclusiveMinimum": 0, "description": "what the jaws close on, mm (default the stock box X for fresh stock, the part's X for a setup that follows)"}),
                    "shim": json!({"type": "number", "minimum": 0, "description": "thickness of the shim strips under the work, mm"}),
                    "shims": arr(obj(json!({"name": t("string", "name"), "min": nums(2, "min corner, work X/Y"), "max": nums(2, "max corner, work X/Y")}), &[], "a shim strip"), "the shim strips"),
                }),
                &["station"],
                "the vise station",
            ),
        ], "description": "the vise station that holds the work: jaws and shims as fixtures, on_table, fixture clearance, rcnc VISE=, the machine's moving jaw closed on the work"}),
        ("cam_machine", "vise") => arr(
            obj(
                json!({
                    "name": t("string", "station name, e.g. left"),
                    "fixed_face": t("number", "machine X of the fixed jaw's face"),
                    "fixed_side": json!({"type": "number", "enum": [1, -1], "description": "1: the fixed jaw is on the work's +X side; -1: its -X side"}),
                    "y": t("number", "machine Y of the jaws' middle"),
                    "ledge_z": t("number", "machine Z of the parallels the work (or its shims) sits on"),
                    "grip": t("number", "how high the jaws grip above the ledges, mm (4.7)"),
                    "jaw_length": t("number", "mm (95.5)"),
                    "jaw_thickness": t("number", "how thick the jaw fixtures are drawn, mm (12.7)"),
                    "clearance": t("number", "how far over the jaws the tool stays beside them, mm (0.3)"),
                    "fixed_name": t("string", "what the fixed jaw is called (fixed jaw)"),
                    "moving": arr(obj(json!({"part": t("string", "a part or assembly name"), "grid": t("number", "moves only in whole steps of this, mm (0: freely)")}), &["part"], "a moving-jaw part"), "parts that move with the moving jaw"),
                    "moving_face": t("number", "machine X of the moving jaw's face as modelled"),
                }),
                &["name"],
                "a vise station",
            ),
            "the vise's stations (replaces the list)",
        ),
        ("cam_machine", "move") => json!({"type": "object", "additionalProperties": xyz("[dx, dy, dz]"), "description": "parts moved as modelled: {part or assembly name: [dx, dy, dz]}"}),
        ("create_cam" | "edit_cam", "rcnc") => obj(
            json!({
                "require_guard": t("boolean", "an (RCNC REQUIRE_GUARD) line: rcnc refuses Cycle Start unless its bog guard (feed hold when the heard spindle speed sags) is armed"),
                "record_audio": t("boolean", "an (RCNC RECORD_AUDIO) line: rcnc records the run's sound beside the program"),
                "speed_dwell": json!({"type": "number", "minimum": 0, "description": "seconds in air after each spindle start or speed change (G4 P), where the bog guard learns the no-load speed (default 3; 0: none)"}),
                "stock_note": t("string", "a (STOCK ...) line under the title: the stock the program is for, e.g. \"26.6 x 101 x 12.34 6061 as measured 2026-11-20\""),
                "vise": en(&["", "left", "right"], "Find stock from the vise location rcnc saved: left (the station left of the fixed centre block, VISE=1) or right (VISE=-1); X from the saved jaw, no jog to the stock"),
                "jaw_at": t("number", "with vise: work X of the fixed jaw's face (JAWAT=) where it grips narrower than the stock box (op 2 on op 1's walls); default from the fixtures"),
            }),
            &[],
            "requests only the rcnc post writes",
        ),
        ("create_cam" | "edit_cam", "follows") => t("string", "name of an earlier Manufacture tab whose leftover stock this setup starts from"),
        ("create_cam" | "edit_cam", "min_rpm") => t("number", "slowest useful spindle speed"),
        ("create_cam" | "edit_cam", "max_rpm") => t("number", "fastest spindle speed"),
        ("create_cam" | "edit_cam", "clearance") => t("number", "rapid height above the stock, mm"),
        ("create_cam" | "edit_cam", "retract") => t("number", "height above the material where feeds start, mm"),
        ("simulate_cam" | "export_cam_simulation" | "export_setup_sheet" | "export_gcode" | "verify_gcode", "stations") => json!({"type": "array", "items": {"type": "string"}, "description": "for a job's lead setup: only these of the job's setups (names), e.g. op 1 alone for the first cycle"}),
        ("create_cam" | "edit_cam", "with") => json!({"type": "array", "items": {"type": "string"}, "description": "setups machined in the same program as this one, each at its own station (its own on_table and work_offset); this setup leads the job"}),
        ("create_cam" | "edit_cam", "work_offset") => json!({"type": "integer", "minimum": 1, "maximum": 6, "description": "work offset: 1 = G54 (default) … 6 = G59, e.g. one per vise station; probing writes to it"}),
        ("create_cam" | "edit_cam", "fixture_clearance") => t("number", "how far over a fixture's top toolpaths lift where the tool passes over it, mm (default: the retract, at least 1)"),
        ("create_cam" | "edit_cam", "rapid_rate") => t("number", "rapid rate, mm/min (for the cycle time)"),
        ("create_cam" | "edit_cam", "arcs") => t("boolean", "write G2/G3 arcs (default true)"),
        ("create_cam" | "edit_cam", "program") => t("integer", "program number"),
        ("import_tool_library", "path") => t("string", "Fusion 360 .json/.tools library or a tools.json"),
        ("import_tool_library", "cam") => json!({"type": "integer", "minimum": 0, "description": "also add every tool to this Manufacture tab"}),
        ("import_cutlog", "path") => t("string", "the <program>.cutlog.json rcnc wrote beside the program"),
        ("import_cutlog", "apply") => t("boolean", "write the suggested spindle efficiency and chatter scale into the setup's machine"),
        ("import_tool_library", "material") => t("string", "every imported tool is this material, whatever the file says (carbide, hss, cobalt)"),
        ("cam_tool_library" | "cam_tool", "kind") => en(&cam_keys(&crate::cam::ToolKind::ALL, crate::cam::ToolKind::key), "tool kind"),
        ("cam_tool_library", "search") => t("string", "search words, e.g. '6 flat'"),
        ("cam_tool", "preset") => t("string", "library search, e.g. 'Ø6 flat end mill'"),
        ("cam_tool", "id") => t("integer", "edit (or delete) this tool"),
        ("cam_tool", "holder") => {
            json!({"oneOf": [t("string", "a holder preset name"), json!({"type": "array", "items": xy("[diameter, height]"), "description": "outline from the holder's bottom up"})], "description": "tool holder"})
        }
        ("cam_tool", "material") => en(&["carbide", "hss", "cobalt"], "tool material"),
        ("cam_op", "kind") => en(&cam_keys(&crate::cam::OpKind::ALL, crate::cam::OpKind::key), "operation kind (to add one)"),
        ("cam_op", "id") => t("integer", "edit (or delete) this operation"),
        ("cam_op", "tool") => t("integer", "tool id or tool number"),
        ("cam_op", "side") => en(&["outside", "inside", "both"], "contour / trace side"),
        ("cam_op", "sketches") => json!({"type": "array", "items": {"type": ["integer", "string"]}, "description": "trace/vcarve: sketch feature ids or names"}),
        ("cam_op", "at") => {
            json!({"type": ["array", "null"], "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "only the pocket or holes around this [x, y]"})
        }
        ("cam_op", "points") => arr(xy("[x, y]"), "explicit hole positions, work coordinates"),
        ("cam_op", "edges") => arr(xyz("[x, y, z]"), "deburr: points on the edges to do"),
        ("simulate_cam" | "export_cam_simulation" | "verify_gcode", "detail") => obj(
            json!({
                "box": json!({"type": "object", "description": "the region to look at closely, in this setup's work coordinates (default the whole stock)", "properties": {"min": xyz("corner"), "max": xyz("opposite corner")}, "required": ["min", "max"], "additionalProperties": false}),
                "cell": json!({"type": "number", "minimum": 0.001, "description": "grid spacing in mm (default chosen for about 3 million triangles over the box: ~0.15 mm for a whole 80 mm part, ~0.01 mm for a 5 mm box)"}),
                "upto_operation": t("integer", "show the stock as it is when this operation (id, of this setup) starts"),
                "spacing": json!({"type": "number", "minimum": 0.005, "description": "spacing of the points measured on the design's faces, mm (default twice the cell)"}),
                "colour": en(&["deviation", "operation"], "picture colours: deviation from the design (blue stock left, red cut in) or the operation that cut each surface"),
                "range": json!({"type": "number", "minimum": 0.0001, "description": "deviation picture: mm at full blue / red (default 0.05)"}),
            }),
            &[],
            "high-detail simulation instead of the stock simulation (export_cam_simulation: as a page; colour is the one it opens with there too): what this setup and the ones it follows leave, each move swept exactly, compared with the design part",
        ),
        ("simulate_cam", "resolution") => json!({"type": "integer", "minimum": 50, "maximum": 2000, "description": "cells along the longer stock side (default 500)"}),
        ("simulate_cam" | "render_cam" | "render_simulation" | "solve_simulation", "width") => width(900),
        ("simulate_cam" | "render_cam" | "render_simulation" | "solve_simulation", "height") => height(700),
        ("render_cam", "operation") => t("integer", "only this operation id"),
        ("create_cam" | "edit_cam", "on_table") => xyz("where the setup sits on the machine model's table, from its table point, mm"),
        ("cam_machine", "cam") => common("cam").unwrap(),
        ("cam_machine", "import") => t("string", "STEP or Parasolid (.x_t) assembly of the machine to read"),
        ("cam_machine", "name") => t("string", "machine name, or a path to a machine .json file"),
        ("cam_machine", "carriers") => json!({"type": "object", "properties": {}, "additionalProperties": en(&["base", "x", "y", "z"], "what carries it"), "description": "part or assembly name → base, x, y or z"}),
        ("cam_machine", "rides") => json!({"type": "array", "items": en(&["base", "x", "y", "z"], "carrier"), "minItems": 3, "maxItems": 3, "description": "what the X, Y and Z axes ride on"}),
        ("cam_machine", "spindle_on") => en(&["base", "x", "y", "z"], "what carries the spindle"),
        ("cam_machine", "table_on") => en(&["base", "x", "y", "z"], "what carries the work"),
        ("cam_machine", "travel") => json!({"type": "array", "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}, "minItems": 3, "maxItems": 3, "description": "[[min, max] for X, Y, Z], mm from the modelled position"}),
        ("cam_machine", "spindle") => xyz("where the tool comes out, model coordinates"),
        ("cam_machine", "table") => xyz("the table point setups are placed from, model coordinates"),
        ("cam_machine", "holders") => t("boolean", "tool holders hang below the spindle point"),
        ("cam_machine", "remove") => arr(t("string", "part or assembly name"), "take these parts off the machine"),
        ("cam_machine", "add") => arr(
            obj(
                json!({"name": t("string", "name (replaces parts of that name)"), "step": t("string", "STEP or Parasolid (.x_t) file of it"), "cylinder": json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "[diameter, height]"}), "box": xyz("[x, y, z] size"), "at": xyz("where the middle of its bottom goes, from the table point")}),
                &["name"],
                "something standing on the table",
            ),
            "add things that ride on the table",
        ),
        ("cam_machine", "on_table") => xyz("with cam: where the setup sits from the table point"),
        ("cam_template", "save") => t("string", "save the operations as a template of this name"),
        ("cam_template", "apply") => t("string", "add this template's operations"),
        ("cam_template", "delete") => t("string", "delete this template"),
        ("cam_template", "operations") => arr(t("integer", "operation id"), "operations to save (default all)"),
        ("cam_template", "cam") => common("cam").unwrap(),
        ("cam_soft_jaws", "enabled") => t("boolean", "false removes the jaws"),
        ("cam_soft_jaws", "machine_jaws") => t("boolean", "also make the Manufacture tab that machines the jaws"),
        ("cam_soft_jaws", "print_jaws") => t("boolean", "put both jaws in a Part Studio for printing"),
        ("cam_soft_jaws", "export_step") => out_path("write the printed jaws as STEP here"),
        ("create_cam" | "edit_cam", "save_machine") => t("boolean", "also keep this setup's machine settings as the user's machine"),
        ("create_cam" | "edit_cam" | "cam_tool" | "cam_op", "coolant") => json!({"oneOf": [
            en(&["auto", "off", "flood", "mist"], "coolant (auto: the setup's, or by stock material)"),
            t("boolean", "true = flood, false = auto")
        ], "description": "coolant"}),
        ("cam_tool", "tapping_head") => t("boolean", "taps: held in a self-reversing tapping head (no G84 or spindle reversal)"),
        ("cam_tool", "reverse_ratio") => json!({"type": "number", "exclusiveMinimum": 0, "description": "the tapping head's reverse ratio (default 1.75)"}),
        ("cam_op", "seam") => xy("contour: start and end on the side nearest this work point [x, y]; trace: open lines start at the end nearest it"),
        ("cam_op", "rpm") => t("number", "this operation's spindle speed instead of the tool's"),
        ("cam_op", "feed") => t("number", "this operation's cutting feed, mm/min, instead of the tool's"),
        ("cam_op", "plunge_feed") => t("number", "this operation's plunge feed, mm/min, instead of the tool's"),
        ("cam_op", "pause") => t("string", "a stop for the operator before this operation, with this message (e.g. \"Blow the chips out of the two carrier bores\"): the tool goes up, spindle and coolant off, the message, M0; the operation starts them again (empty: none). Before a probe's Find bores, say \"bore\" in it: rcnc then skips the stop when its probe tool change already had the bores cleaned"),
        ("cam_op", "spring_pass") => t("boolean", "contour: the last lap once more at the same size; bore: rough by helix 0.1 inside, then a full lap at the final radius at full depth and a spring lap"),
        ("cam_op", "feed_schedule") => t("boolean", "roughing ops (adaptive, pocket, clear, face, contour with leave > 0): after the toolpath is made, simulate it and set each cutting move's feed so the spindle runs at the target power (power_target, else the setup's feed_target, else 60% of the power the spindle has at the tool's speed: 671 W at 9000 on the DMC2; never over power_cap, default the spindle's caution: 850 W at 9000), faster where the tool is lightly engaged (up to feed_max_scale × the feed and the machine's max_feed), slower a tool radius before walls and corners (down to 0.3 × the feed or a 0.02 mm chip), force, bend, stress and chip kept within limits; long moves are split so the feed can change along them; finishing ops keep their feed. null = the setup's feed_schedule. The op's warnings and the setup sheet report time and peak / mean power before and after"),
        ("cam_op", "feed_max_scale") => t("number", "feed_schedule: the most a move's feed may be raised, × the programmed feed (default 2; never past the machine's max_feed)"),
        ("create_cam" | "edit_cam", "feed_schedule") => t("boolean", "default for every roughing op's feed_schedule (see cam_op): feeds set move by move from the simulated cut so the spindle runs at feed_target; off by default"),
        ("create_cam" | "edit_cam", "feed_target") => t("number", "the power the feed schedule aims at, W at the spindle shaft (the cutting model's power, as simulate_cam's power_w); default 60% of the power the spindle has at the tool's speed, never over its caution"),
        ("cam_op", "chip_thinning") => t("boolean", "adaptive: raise the cutting feed for radial chip thinning (at most ×1.5)"),
        ("cam_op", "probing") => json!({"type": "object", "description": "probe: what to find and set", "properties": {
            "cycle": en(&["z", "edge", "corner", "bore", "boss"], "z: the top (sets Z); edge: one side (X or Y); corner: X and Y; bore / boss: a middle (X and Y)"),
            "side": t("string", "edge: left, right, front, back; corner: front_left, front_right, back_left, back_right"),
            "on_part": t("boolean", "the part's faces instead of the stock's"),
            "size": t("number", "bore/boss diameter (with at as its middle); 0 = found on the part"),
            "depth": t("number", "mm below the top the ball touches walls"),
            "clearance": t("number", "start gap to the surface, mm"),
            "overtravel": t("number", "mm past the expected surface before giving up"),
            "inset": t("number", "corner: mm from the corner the sides are touched"),
            "with_z": t("boolean", "corner: touch the top too and set Z"),
            "tolerance": t("number", "rcnc, stock top or middle (which rcnc's Find stock wizard does): largest difference between probed and stock size, mm (default 1); two bores in a row (rcnc Find bores): largest error in their spacing"),
            "max_turn": t("number", "rcnc, two bores in a row: how far the part may be turned, degrees (default 0.2)"),
            "jaw_x": t("number", "rcnc Find stock: -1 or 1 takes X from the fixed vise jaw on that side of the stock instead of the stock's two X faces (put it on either stock probe); rcnc touches the jaw beyond the stock's +Y end, so the stock must be shorter than the jaw"),
            "x_face": t("number", "the stock's middle (cycle boss, not on_part): -1 or 1 takes X from that one X face of the stock and the stock's X size; the other X face is not touched (stock with one end out of the probe's reach, e.g. a plate at the edge of the table). rcnc: XFACE= on Find stock (put it on either stock probe); the fixed jaw (jaw_x, or the setup's vise) wins"),
            "jaw_z": t("number", "rcnc Find stock with jaw_x: work Z where the probe touches the jaw (between the parallels and the jaw's top)"),
            "jaw_at": t("number", "rcnc Find stock with jaw_x: work X of the face against the fixed jaw when it isn't the stock's (a wall an earlier setup machined)"),
            "find_size": json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2, "description": "rcnc Find stock: [x, y] size to check instead of the stock box's (ends machined to length in an earlier setup; on either stock probe)"})
        }}),
        ("cam_soft_jaws", "one_piece") => t("boolean", "printed only: one block between the vise jaws, squeezed round the part, instead of two jaws"),
        ("cam_soft_jaws", "mount") => {
            let presets: Vec<&str> = crate::cam::JAW_MOUNTS.iter().map(|m| m.1).collect();
            let fields = serde_fields(&crate::cam::JawMount::default(), &[], "mount field");
            json!({"oneOf": [
                json!({"type": "string", "description": format!("a preset ({}) or \"none\"", presets.join(", "))}),
                json!({"type": "null", "description": "no mounting (plain blanks)"}),
                obj(Value::Object(fields), &[], "mounting fields over the current one"),
            ], "description": "how the jaws bolt into the vise"})
        }
        ("insert_standard_part", "standard") => {
            let keys: Vec<&str> = crate::stdparts::STANDARDS.iter().map(|s| s.key).collect();
            json!({"type": "string", "description": format!("standard key or name from list_standard_parts ({})", keys.join(", "))})
        }
        ("insert_standard_part", "size") => {
            json!({"type": ["string", "number"], "description": "size label (\"M5\", \"608\", \"NEMA 17\", \"2020\") or number (default the standard's usual size)"})
        }
        ("insert_standard_part", "length") => json!({"type": "number", "exclusiveMinimum": 0, "description": "length, mm, for screws, pins, shafts, motors and extrusions"}),
        ("export_setup_sheet", "path") => out_path("the .html setup sheet"),
        ("export_cam_simulation" | "export_simulation_web", "path") => out_path("the .html page"),
        ("verify_gcode", "picture") => out_path("with detail: save a PNG of the high-detail result here (coloured by detail.colour)"),
        ("verify_gcode", "page") => out_path("with detail: save the high-detail web page here (.html)"),
        ("export_cam_simulation", "resolution") => json!({"type": "integer", "minimum": 50, "maximum": 2000, "description": "cells along the longer stock side (default 500)"}),
        ("export_gcode", "path") => out_path("the G-code file"),
        ("export_gcode", "allow_problems") => t("boolean", "write the program even though its simulation finds problems, as <name>.UNSAFE.<ext> with an UNSAFE header (never to run)"),
        ("export_gcode" | "verify_gcode", "resolution") => json!({"type": "integer", "minimum": 50, "maximum": 2000, "description": "simulation cells along the longer stock side (default 500)"}),
        ("verify_gcode", "path") => t("string", "the G-code file to check"),
        ("verify_gcode", "programs") => json!({"type": "array", "minItems": 1, "description": "several programs to check in one call (instead of cam and path), simulated side by side", "items": {"type": "object", "required": ["cam", "path"], "additionalProperties": false, "properties": {
            "cam": t("integer", "the Manufacture tab (a job's lead setup for a job's program)"),
            "path": t("string", "the G-code file to check"),
            "stations": json!({"type": "array", "items": {"type": "string"}, "description": "for a job's lead setup: only these of the job's setups (names)"}),
            "resolution": json!({"type": "integer", "minimum": 50, "maximum": 2000, "description": "simulation cells along the longer stock side (default: the call's, else 500)"}),
        }}}),
        ("plan_part_job", "name") => t("string", "the job's name: setups \"<name> op1 bottom\" and \"<name> op2 top\""),
        ("plan_part_job", "studio") => t("integer", "the Part Studio of the part"),
        ("plan_part_job", "stock") => obj(json!({"size": nums(3, "the blank as measured, x, y, z, mm"), "material": t("string", "e.g. 6061-T6, Brass C360")}), &["size", "material"], "the blank"),
        ("plan_part_job", "op1") => obj(json!({"station": t("string", "vise station (default left)"), "shim": t("number", "shim thickness under the blank, mm"), "shims": arr(obj(json!({"name": t("string", "name"), "min": nums(2, "min corner, work X/Y"), "max": nums(2, "max corner, work X/Y")}), &[], "a shim strip"), "shim strips"), "orient": t("string", "the side op 1 machines first (default bottom)"), "z_reference": t("string", "rcnc Z reference (default Vise; none on shims)"), "work_offset": t("integer", "default 1 (G54)")}), &[], "op 1"),
        ("plan_part_job", "op2") => obj(json!({"station": t("string", "vise station (default right)"), "shim": t("number", "shim thickness, mm"), "shims": arr(obj(json!({"name": t("string", "name"), "min": nums(2, "min corner, work X/Y"), "max": nums(2, "max corner, work X/Y")}), &[], "a shim strip"), "shim strips"), "origin": t("string", "work zero (default part_bottom_center)"), "z_reference": t("string", "rcnc Z reference (default Vise)"), "work_offset": t("integer", "default 2 (G55)")}), &[], "op 2"),
        ("plan_part_job", "face") => t("number", "op 1's facing of the blank top, mm (default 0.2)"),
        ("plan_part_job", "carrier") => obj(json!({"points": arr(nums(2, "[x, y]"), "two locating bores in the carrier between or beside the parts, work X/Y"), "diameter": t("number", "mm (default 7.5)"), "probe_depth": t("number", "Find bores depth below the carrier top, mm (default 1)")}), &[], "the carrier's locating bores"),
        ("plan_part_job", "seam_chamfer") => t("number", "op 2's top chamfer that hides the op 1 / op 2 seam, mm"),
        ("plan_part_job", "rough_levels") => t("number", "op 1 roughing levels (default levels of up to 6 mm)"),
        ("plan_part_job", "rough_cap") => t("number", "op 1 roughing power cap, W (default the spindle's caution at the roughing speed)"),
        ("plan_part_job", "face2_levels") => t("number", "op 2 facing levels (default levels of up to 2 mm)"),
        ("plan_part_job", "speeds") => obj(
            json!({"rough_rpm": t("number", "roughing speed"), "face_rpm": t("number", "facing speed"), "fin_rpm": t("number", "finishing speed"), "ch_rpm": t("number", "chamfer mill speed"), "feed": t("number", "mm/min"), "fin_feed": t("number", "finishing feed"), "plunge": t("number", "plunge feed"), "ch_feed": t("number", "chamfer feed"), "bore_feed": t("number", "carrier bore feed"), "target": t("number", "roughing power target, W"), "face2_stepover": t("number", "op 2 facing stepover, mm")}),
            &[],
            "speeds and feeds over the material's",
        ),
        ("plan_part_job", "tools") => obj(
            json!({"chamfer": json!({"type": "object", "additionalProperties": true, "description": "cam_tool arguments over T1 (ALUMINUM chamfer 90, stick-out 22)"}), "flat": json!({"type": "object", "additionalProperties": true, "description": "cam_tool arguments over T24 (3 FLUTE DLC 1/4, stick-out 24)"}), "probe": json!({"type": "object", "additionalProperties": true, "description": "cam_tool arguments over T99 (touch probe)"})}),
            &[],
            "the tools",
        ),
        ("plan_part_job", "ops") => json!({"type": "object", "additionalProperties": {"type": "object", "additionalProperties": true, "description": "cam_op arguments"}, "description": "{\"op1.<key>\": {cam_op arguments}}: change a standard operation (null removes an argument)"}),
        ("plan_part_job", "skip") => arr(t("string", "op1.<key> or op2.<key>"), "standard operations left out, e.g. op2.edge_break"),
        ("plan_part_job", "extra") => arr(
            obj(
                json!({"setup": en(&["op1", "op2"], "which setup (default op2)"), "before": t("string", "a standard operation's key"), "after": t("string", "a standard operation's key"), "key": t("string", "this one's key"), "op": json!({"type": "object", "additionalProperties": true, "description": "cam_op arguments, with kind"})}),
                &["op"],
                "one of the part's own operations",
            ),
            "the part's own operations (default before edge_break)",
        ),
        ("plan_part_job", "with") => arr(t("string", "a setup name"), "more setups in the job, e.g. an engraving setup made after"),
        ("plan_part_job", "require_guard") => t("boolean", "(RCNC REQUIRE_GUARD) in the programs (default true)"),
        ("plan_part_job", "build") => t("boolean", "build both setups at the end and report their times (default true)"),
        ("compare_gcode", "a") => t("string", "the first G-code file (e.g. the program that was cut)"),
        ("compare_gcode", "b") => t("string", "the second G-code file (e.g. the re-post)"),
        ("compare_gcode", "tolerance") => json!({"type": "number", "exclusiveMinimum": 0, "description": "mm a cutting path may stray and still count as the same (default 0.01)"}),
        ("compare_gcode", "all") => t("boolean", "also list the identical operations"),
        ("create_simulation" | "edit_simulation", "material") => en(&fea_materials(), "material for every part (\"\" = each part's own)"),
        ("create_simulation" | "edit_simulation", "mesh_size") => json!({"type": ["number", "null"], "exclusiveMinimum": 0, "description": "element size, mm (null = auto)"}),
        ("create_simulation" | "edit_simulation", "mode") => en(&["simple", "advanced"], "simple: supports and loads; advanced: crackh3d's BCs and solver (static)"),
        ("create_simulation" | "edit_simulation", "solver") => en(&["iterative", "direct"], "advanced: CG+AMG (default) or sparse Cholesky"),
        ("create_simulation" | "edit_simulation", "gravity") => json!({"oneOf": [xyz("acceleration in g"), json!({"type": "null"})], "description": "advanced: acceleration of the whole part in g (null = none)"}),
        ("create_simulation" | "edit_simulation", "bcs") => arr(
            json!({"type": "object", "properties": {
                "type": en(&crate::fea_adv::BcType::KINDS, "what the BC does"),
                "u": json!({"type": "array", "items": {"type": ["number", "null"]}, "minItems": 3, "maxItems": 3, "description": "displacement / remote_rigid: mm per axis, null = free"}),
                "rot": json!({"type": "array", "items": {"type": ["number", "null"]}, "minItems": 3, "maxItems": 3, "description": "remote_rigid: rad per axis, null = free"}),
                "p": t("number", "pressure, MPa"), "t": xyz("traction, MPa"), "f": xyz("force, N"), "k": xyz("spring stiffness per area, N/mm³"),
                "point": xyz("remote reference point"), "force": xyz("remote force, N"), "moment": xyz("remote moment, N·mm"), "at": xyz("point_force: where"),
                "faces": arr(face_pick("a face ref"), "faces it acts on"), "name": t("string", "name")
            }, "required": ["type"], "additionalProperties": false, "description": "one boundary condition"}),
            "advanced boundary conditions (replace the list)",
        ),
        ("create_simulation" | "edit_simulation", "periodic") => arr(
            obj(
                json!({"a": arr(face_pick("a face ref"), "side A (leads)"), "b": arr(face_pick("a face ref"), "side B (follows A)"), "offset": xyz("from A to B (default from the faces' centres)"), "jump": xyz("u_B - u_A, mm"), "name": t("string", "name")}),
                &[],
                "one periodic pair",
            ),
            "advanced periodic pairs (replace the list)",
        ),
        ("create_simulation" | "edit_simulation", "refine") => t("boolean", "refine the mesh at small holes and fillets (default true)"),
        ("create_simulation" | "edit_simulation", "mesh_controls") => arr(
            obj(
                json!({"faces": arr(face_pick("a face ref"), "faces to mesh finer"), "size": json!({"type": "number", "exclusiveMinimum": 0, "description": "element size on the faces, mm"}), "name": t("string", "name")}),
                &["size"],
                "one mesh control",
            ),
            "mesh controls: smaller elements on chosen faces (replace the list)",
        ),
        ("create_simulation" | "edit_simulation", "modes") => json!({"type": "integer", "minimum": 1, "maximum": 50, "description": "modal: how many modes (default 6)"}),
        ("create_simulation" | "edit_simulation", "print") => json!({"oneOf": [
            json!({"type": "null", "description": "solid, isotropic"}),
            json!({"type": "boolean", "description": "true: the default print settings; false: solid"}),
            obj(
                json!({"model": en(&["layered", "isotropic"], "layered: weaker across the layers (default); isotropic: average modulus, weakest strength"),
                    "infill": json!({"type": "number", "minimum": 0, "maximum": 100, "description": "sparse infill density, % (default 20)"}),
                    "pattern": en(&["grid", "triangles", "honeycomb", "gyroid"], "infill pattern (default grid)"),
                    "walls": json!({"type": "integer", "minimum": 0, "description": "wall loops (default 2)"}),
                    "line_width": json!({"type": "number", "exclusiveMinimum": 0, "description": "mm (default 0.45)"}),
                    "top_bottom": json!({"type": "integer", "minimum": 0, "description": "solid top and bottom layers (default 4)"}),
                    "layer_height": json!({"type": "number", "exclusiveMinimum": 0, "description": "mm (default 0.2)"}),
                    "build_dir": xyz("the printer's Z in the Part Studio's axes (default [0,0,1])"),
                    "layer_bond": json!({"type": "number", "minimum": 0.05, "maximum": 1.5, "description": "layer bond over the data sheet's Z strength (default 1; 0.5-0.8 for cool, fast or tall prints)"})}),
                &[],
                "FDM print settings",
            ),
        ], "description": "3D-printed plastic parts (FDM): walls and top/bottom solid, infill inside, layered or isotropic"}),
        ("create_simulation" | "edit_simulation", "loss_factors") => {
            json!({"type": "object", "additionalProperties": {"type": "number"}, "description": "structural loss factor η per material name"})
        }
        ("create_simulation" | "edit_simulation", "transient") => obj(
            json!({"profile": en(&["step", "ramp", "pulse", "sine"], "load over time"), "time": t("number", "ramp/pulse length, s"), "frequency": t("number", "sine, Hz"), "duration": json!({"type": ["number", "null"], "description": "s (null = five periods of the lowest mode)"}), "steps": json!({"type": "integer", "minimum": 10, "maximum": 20000, "description": "time steps (default 400)"}), "damping": json!({"type": "number", "minimum": 0, "maximum": 1, "description": "fraction of critical (default 0.02)"})}),
            &[],
            "transient settings",
        ),
        ("create_simulation" | "edit_simulation", "flow") => obj(
            json!({
                "domain": en(&["external", "internal"], "external (default): a wind tunnel box round the parts; internal: the space inside the parts, reached from the openings (close each opening with a lid part and pick the lid's inner face)"),
                "fluid": en(&["air", "water"], "the fluid (default air, 20 °C)"),
                "density": json!({"type": ["number", "null"], "exclusiveMinimum": 0, "description": "kg/m³, overrides the fluid's"}),
                "viscosity": json!({"type": ["number", "null"], "exclusiveMinimum": 0, "description": "dynamic viscosity Pa·s, overrides the fluid's"}),
                "wind": xyz("external: the fluid's velocity far from the parts, m/s (default [5, 0, 0])"),
                "tunnel": json!({"oneOf": [arr(xyz("a corner, mm"), "two corners of the tunnel box"), json!({"type": "null"})], "description": "external: the tunnel's box (null = 1.5 part sizes round the parts, 4 downstream)"}),
                "openings": arr(
                    obj(
                        json!({
                            "type": en(&["velocity", "flow_rate", "pressure", "fan"], "velocity: inlet at speed; flow_rate: inlet at flow; pressure: an outlet open to the surroundings; fan: a pressure source following a straight fan curve (the flow comes from the duct's resistance)"),
                            "speed": t("number", "velocity: m/s into the fluid, along the face normal"),
                            "flow": t("number", "flow_rate: l/min in; fan: l/min with nothing in the way"),
                            "pressure": t("number", "pressure: Pa above ambient (default 0); fan: Pa at which it stalls"),
                            "faces": arr(face_pick("a face ref"), "the opening's faces (planar lid faces facing the fluid)"),
                            "name": t("string", "name"),
                            "suppressed": t("boolean", "left out of the run"),
                        }),
                        &["type"],
                        "one opening",
                    ),
                    "openings (replace the list)",
                ),
                "cell": json!({"type": ["number", "null"], "exclusiveMinimum": 0, "description": "cell size, mm (null = auto: about 4 million cells on a GPU, 300 000 on a CPU)"}),
                "time": json!({"type": ["number", "null"], "exclusiveMinimum": 0, "description": "seconds of flow to simulate (null = until it settles, at most 12 times through the box)"}),
                "turbulence": t("boolean", "Smagorinsky large-eddy model (default true; needed for air at mm scales)"),
            }),
            &[],
            "flow study settings (analysis flow)",
        ),
        ("render_simulation" | "solve_simulation", "plane") => en(&["x", "y", "z"], "flow: the slice's normal axis (default the box's thinnest axis)"),
        ("render_simulation" | "solve_simulation", "at") => t("number", "flow: the slice's position along that axis, mm (default the box's middle)"),
        ("create_simulation" | "edit_simulation", "supports") => arr(
            obj(
                json!({"kind": en(&["fixed", "roller"], "support kind (default fixed)"), "faces": arr(face_pick("a face ref"), "faces held"), "name": t("string", "name")}),
                &[],
                "one support",
            ),
            "supports (replace the list)",
        ),
        ("create_simulation" | "edit_simulation", "loads") => arr(
            obj(
                json!({"kind": en(&["force", "pressure", "gravity"], "load kind (default force)"), "value": t("number", "N (force), MPa (pressure) or g (gravity)"),
                    "direction": json!({"oneOf": [en(&["+x", "x", "-x", "+y", "y", "-y", "+z", "z", "-z"], "an axis"), xyz("a vector")], "description": "direction (default -z)"}),
                    "normal": t("boolean", "force pushes into the faces"), "faces": arr(face_pick("a face ref"), "loaded faces (force, pressure)"),
                    "at": xyz("only the faces within radius of this point"), "radius": json!({"type": "number", "exclusiveMinimum": 0, "description": "mm, with at"}), "name": t("string", "name")}),
                &[],
                "one load",
            ),
            "loads (replace the list)",
        ),
        ("mass_properties", "density") => json!({"type": "number", "exclusiveMinimum": 0, "description": "density, g/cm³, for every part (default each part's material)"}),
        ("mass_properties", "material") => en(&materials(), "material for every part (default each part's own)"),
        ("ray_cast", "origins") => arr(xyz("[x, y, z]"), "ray start points, mm"),
        ("ray_cast", "direction") => xyz("ray direction"),
        ("classify_points", "points") => arr(xyz("[x, y, z]"), "points to classify, mm"),
        ("classify_points", "tolerance") => json!({"type": "number", "exclusiveMinimum": 0, "description": "distance counted as on the surface, mm (default 1e-4)"}),
        _ => return None,
    })
}

/// Fill in every tool's schema: shared and specific property specs, the fields CAM tools overlay
/// onto their structs, `rollback` on the modelling tools, and no properties beyond the listed ones.
pub(super) fn complete(tools: &mut [Value]) {
    for tool in tools.iter_mut() {
        let name = tool["name"].as_str().unwrap_or("").to_string();
        let schema = &mut tool["inputSchema"];
        let mut props = schema["properties"].as_object().cloned().unwrap_or_default();
        // fields the CAM tools copy onto their serde structs
        let extra = match name.as_str() {
            "create_cam" | "edit_cam" => serde_fields(&crate::cam::Cam::default(), &["tools", "ops", "next_id", "soft_jaws", "jaws_of"], "setup field"),
            "cam_tool" => serde_fields(&crate::cam::Tool::default(), &["id", "kind", "holder_name"], "tool field"),
            "cam_op" => serde_fields(&crate::cam::Operation::default(), &["id", "kind", "tool", "edge_picks"], "operation field"),
            "cam_soft_jaws" => serde_fields(&crate::cam::SoftJaws::default(), &[], "soft jaw field"),
            _ => Map::new(),
        };
        let mut extra = extra;
        // fields serde leaves out at their defaults, so serde_fields can't see them
        let hidden: &[(&str, &str)] = match name.as_str() {
            "cam_tool" => &[("tapping_head", "boolean"), ("reverse_ratio", "number"), ("neck_length", "number")],
            "create_cam" | "edit_cam" => &[("stay_down", "boolean"), ("feed_schedule", "boolean"), ("feed_target", "number")],
            "cam_op" => &[
                ("chip_thinning", "boolean"),
                ("probing", "object"),
                ("tip_offset", "number"),
                ("feed_schedule", "boolean"),
                ("feed_max_scale", "number"),
                ("rpm", "number"),
                ("feed", "number"),
                ("plunge_feed", "number"),
                ("seam", "array"),
                ("spring_pass", "boolean"),
                ("max_engagement", "number"),
                ("power_target", "number"),
                ("power_cap", "number"),
                ("build", "boolean"),
                ("pause", "string"),
            ],
            _ => &[],
        };
        for (k, ty) in hidden {
            extra.entry(k.to_string()).or_insert(json!({"type": ty, "description": format!("field `{k}`")}));
        }
        if MODELLING_TOOLS.contains(&name.as_str()) {
            props.insert("rollback".into(), common("rollback").unwrap());
        }
        for (k, v) in &extra {
            if !props.contains_key(k) {
                props.insert(k.clone(), v.clone());
            }
        }
        for (k, v) in props.iter_mut() {
            // a struct field keeps its own meaning over a shared name (soft jaw `height` isn't an image's)
            let spec = specific(&name, k).or_else(|| {
                if v.get("description").is_some() || extra.get(k).is_some_and(|x| !matches!(x["type"].as_str(), Some("array" | "object"))) {
                    None
                } else {
                    common(k)
                }
            });
            if let Some(mut s) = spec {
                // a description written next to the tool wins over the catalogue's
                if let (Some(d), Some(o)) = (v.get("description").cloned(), s.as_object_mut()) {
                    o.insert("description".into(), d);
                }
                *v = s;
            }
        }
        for (k, v) in &extra {
            // listed by the tool without a description: the field's one
            if let Some(p) = props.get_mut(k).filter(|p| p.get("description").is_none()) {
                p["description"] = v["description"].clone();
            }
        }
        schema["properties"] = Value::Object(props);
        schema["additionalProperties"] = json!(false);
    }
}

// ---------------------------------------------------------------- checking arguments

/// "; did you mean 'x'?" when one of `options` is close to `word`.
pub(crate) fn did_you_mean<'a>(word: &str, options: impl IntoIterator<Item = &'a str>) -> String {
    let w = word.to_lowercase();
    let best = options.into_iter().map(|o| (edit_distance(&w, &o.to_lowercase()), o)).min_by_key(|x| x.0);
    match best {
        Some((d, o)) if d <= (word.chars().count() / 3).max(2) => format!("; did you mean '{o}'?"),
        _ => String::new(),
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let cur = row[j];
            row[j] = (prev + usize::from(a[i - 1] != b[j - 1])).min(row[j] + 1).min(row[j - 1] + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(n) if n.is_f64() => "a number",
        Value::Number(_) => "an integer",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

fn type_ok(ty: &str, v: &Value) -> bool {
    match ty {
        "string" => v.is_string(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "null" => v.is_null(),
        _ => true,
    }
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 60 {
        format!("{}…", s.chars().take(60).collect::<String>())
    } else {
        s
    }
}

/// Check `v` against schema `s`; `at` names the value in the error (e.g. `loads[0].faces`).
pub(super) fn validate(s: &Value, v: &Value, at: &str) -> R<()> {
    let name = if at.is_empty() { "arguments" } else { at };
    if let Some(alts) = s.get("oneOf").or_else(|| s.get("anyOf")).and_then(|a| a.as_array()) {
        let mut errs = vec![];
        for alt in alts {
            match validate(alt, v, at) {
                Ok(()) => return Ok(()),
                Err(e) => errs.push((alt.get("type").and_then(|t| t.as_str()).map(|t| type_ok(t, v)).unwrap_or(false), e)),
            }
        }
        // the alternative of the right type says what is wrong; otherwise list what would do
        if let Some((_, e)) = errs.iter().find(|e| e.0) {
            return Err(e.clone());
        }
        let wanted: Vec<String> = alts.iter().filter_map(|a| a.get("description").and_then(|d| d.as_str()).map(String::from)).collect();
        return Err(format!("{name}: got {}, expected {}", short(v), wanted.join(" or ")));
    }
    if let Some(ty) = s.get("type") {
        let types: Vec<&str> = match ty {
            Value::String(t) => vec![t.as_str()],
            Value::Array(a) => a.iter().filter_map(|t| t.as_str()).collect(),
            _ => vec![],
        };
        if !types.is_empty() && !types.iter().any(|t| type_ok(t, v)) {
            return Err(format!("{name}: expected {}, got {} ({})", types.join(" or "), kind_of(v), short(v)));
        }
    }
    if let Some(options) = s.get("enum").and_then(|e| e.as_array()) {
        if !options.contains(v) {
            let list: Vec<String> = options.iter().map(|o| o.as_str().map(String::from).unwrap_or_else(|| o.to_string())).collect();
            let hint = v.as_str().map(|w| did_you_mean(w, list.iter().map(|x| x.as_str()))).unwrap_or_default();
            return Err(format!("{name}: {} is not one of {}{hint}", short(v), list.join(", ")));
        }
    }
    if let Some(x) = v.as_f64() {
        if let Some(m) = s.get("minimum").and_then(|m| m.as_f64()).filter(|m| x < *m) {
            return Err(format!("{name}: {x} is below the minimum {m}"));
        }
        if let Some(m) = s.get("exclusiveMinimum").and_then(|m| m.as_f64()).filter(|m| x <= *m) {
            return Err(format!("{name}: must be more than {m} (got {x})"));
        }
        if let Some(m) = s.get("maximum").and_then(|m| m.as_f64()).filter(|m| x > *m) {
            return Err(format!("{name}: {x} is above the maximum {m}"));
        }
    }
    match v {
        Value::Array(a) => {
            if let Some(n) = s.get("minItems").and_then(|n| n.as_u64()).filter(|n| (a.len() as u64) < *n) {
                return Err(format!("{name}: needs at least {n} items, got {}", a.len()));
            }
            if let Some(n) = s.get("maxItems").and_then(|n| n.as_u64()).filter(|n| (a.len() as u64) > *n) {
                return Err(format!("{name}: takes at most {n} items, got {}", a.len()));
            }
            if let Some(items) = s.get("items") {
                for (i, x) in a.iter().enumerate() {
                    validate(items, x, &format!("{name}[{i}]"))?;
                }
            }
        }
        Value::Object(o) => {
            let props = s.get("properties").and_then(|p| p.as_object());
            for r in s.get("required").and_then(|r| r.as_array()).into_iter().flatten().filter_map(|r| r.as_str()) {
                if !o.contains_key(r) {
                    return Err(if at.is_empty() { format!("give {r}") } else { format!("{name}: give {r}") });
                }
            }
            for (k, x) in o {
                let key = if at.is_empty() { k.clone() } else { format!("{at}.{k}") };
                match (props.and_then(|p| p.get(k)), s.get("additionalProperties")) {
                    (Some(p), _) => validate(p, x, &key)?,
                    (None, Some(ap @ Value::Object(_))) => validate(ap, x, &key)?,
                    (None, Some(Value::Bool(false))) => {
                        let hint = did_you_mean(k, props.into_iter().flat_map(|p| p.keys().map(|s| s.as_str())));
                        let what = if at.is_empty() { "unknown argument".to_string() } else { format!("{name}: unknown key") };
                        return Err(format!("{what} '{k}'{hint}"));
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every property of every tool says what it is: a description, a type (or alternatives),
    /// items for arrays and properties for objects.
    #[test]
    fn schemas_are_complete() {
        fn check(tool: &str, path: &str, p: &Value, described: bool, problems: &mut Vec<String>) {
            if described && p.get("description").is_none() {
                problems.push(format!("{tool}.{path}: no description"));
            }
            if let Some(alts) = p.get("oneOf").and_then(|a| a.as_array()) {
                for (i, a) in alts.iter().enumerate() {
                    check(tool, &format!("{path}|{i}"), a, false, problems);
                }
                return;
            }
            let ty = p.get("type");
            if ty.is_none() {
                problems.push(format!("{tool}.{path}: no type"));
            }
            let is = |t: &str| ty.map(|x| x == t || x.as_array().map(|a| a.iter().any(|y| y == t)).unwrap_or(false)).unwrap_or(false);
            if is("array") {
                match p.get("items") {
                    Some(i) => check(tool, &format!("{path}[]"), i, false, problems),
                    None => problems.push(format!("{tool}.{path}: array without items")),
                }
            }
            if is("object") && p.get("properties").is_none() && !p.get("additionalProperties").map(|a| a.is_object() || a == true).unwrap_or(false) {
                problems.push(format!("{tool}.{path}: object without properties"));
            }
            for (k, x) in p.get("properties").and_then(|x| x.as_object()).into_iter().flatten() {
                check(tool, &format!("{path}.{k}"), x, true, problems);
            }
        }
        let mut problems = vec![];
        let tools = crate::agent::tools();
        for t in tools.as_array().unwrap() {
            let name = t["name"].as_str().unwrap();
            assert!(t["description"].as_str().map(|d| !d.is_empty()).unwrap_or(false), "{name} has no description");
            for (k, p) in t["inputSchema"]["properties"].as_object().unwrap() {
                check(name, k, p, true, &mut problems);
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn unknown_keys_and_enums() {
        let tools = crate::agent::tools();
        let schema = |n: &str| tools.as_array().unwrap().iter().find(|t| t["name"] == n).unwrap()["inputSchema"].clone();
        let e = validate(&schema("render"), &json!({"view": "sideways"}), "").unwrap_err();
        assert!(e.contains("view") && e.contains("iso_front_left"), "{e}");
        let e = validate(&schema("render"), &json!({"veiw": "top"}), "").unwrap_err();
        assert!(e.contains("did you mean 'view'"), "{e}");
        assert!(validate(&schema("render"), &json!({"width": -5}), "").is_err());
        assert!(validate(&schema("render"), &json!({"view": "iso_back_left", "width": 400, "direction": [1, 0, 0]}), "").is_ok());
        let e = validate(&schema("list_geometry"), &json!({"type": "vertices"}), "").unwrap_err();
        assert!(e.contains("faces"), "{e}");
        assert!(validate(&schema("list_geometry"), &json!({"normal": "up"}), "").is_err());
        let e = validate(&schema("sketch_add"), &json!({"sketch_id": 1, "items": [{"type": "circle", "center": [0, 0], "raduis": 3}]}), "").unwrap_err();
        assert!(e.contains("items[0]") && e.contains("radius"), "{e}");
        assert!(validate(&schema("create_simulation"), &json!({"loads": [{"kind": "force", "faces": [{"point": [0, 0, 0], "normal": [1, 0, 0]}], "direction": "-y"}]}), "").is_ok());
        assert!(validate(&schema("create_simulation"), &json!({"loads": [{"kind": "force", "direction": "down"}]}), "").is_err());
        assert!(validate(&schema("cam_op"), &json!({"cam": 0, "kind": "pocket", "stepdown": 1.5, "tabs": 3}), "").is_ok());
        assert!(validate(&schema("cam_op"), &json!({"cam": 0, "kind": "teleport"}), "").is_err());
        assert!(validate(&schema("create_sketch"), &json!({"plane": "diagonal"}), "").is_err());
        assert!(validate(&schema("create_sketch"), &json!({"plane": {"kind": "face", "point": [0, 0, 5], "normal": [0, 0, 1]}}), "").is_ok());
    }

    /// What drawing_add's description says about a section view's cut matches its schema.
    #[test]
    fn drawing_add_describes_through_as_its_schema_does() {
        let tools = crate::agent::tools();
        let t = tools.as_array().unwrap().iter().find(|t| t["name"] == "drawing_add").unwrap();
        let desc = t["description"].as_str().unwrap();
        assert!(desc.contains("through [x,y,z]") && desc.contains("cut (offset"), "{desc}");
        let item = &t["inputSchema"]["properties"]["items"]["items"];
        assert!(validate(item, &json!({"type": "view", "dir": "section:front", "through": [0, 0, 5]}), "").is_ok());
        assert!(validate(item, &json!({"type": "view", "dir": "section:front", "cut": 5}), "").is_ok());
        assert!(validate(item, &json!({"type": "view", "dir": "section:front", "through": 5}), "").is_err());
    }

    #[test]
    fn suggestions() {
        assert_eq!(did_you_mean("dept", ["depth", "draft", "end"]), "; did you mean 'depth'?");
        assert_eq!(did_you_mean("zzzzzz", ["depth", "draft"]), "");
        assert_eq!(edit_distance("lenght", "length"), 2);
    }
}
