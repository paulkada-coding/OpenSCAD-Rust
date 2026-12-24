// Exception-safe C ABI over Manifold's C bindings (manifoldc).
//
// manifoldc is a thin `extern "C"` layer over the C++ API without any
// try/catch, so a C++ exception (std::bad_alloc, a Clipper2 range error on
// huge 2D coordinates, ...) would unwind straight into Rust, which is
// undefined behaviour. Every function here is `noexcept`: it catches all
// exceptions, records the message (see `mshim_last_error`) and returns a
// null pointer / zero. The Rust side (src/ffi.rs) declares exactly these
// functions and nothing from manifoldc directly.
//
// Objects are allocated by manifoldc and freed with `mshim_delete_*`
// (manifoldc's `manifold_delete_*`).
//
// Manifold 4 changed some defaults; the shim asks for the behaviour the mesher
// is built on (that of 3.x, which OpenSCAD uses): the finest relative
// precision for every solid (`Exact`) and no degenerate triangles in solids
// made from meshes.

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <exception>
#include <string>
#include <utility>
#include <vector>

#include "clipper2/clipper.h"
#include "manifold/manifoldc.h"

// Opaque result of the integer Clipper2 functions below.
struct MshimPaths64 {
  Clipper2Lib::Paths64 paths;
};

namespace {

thread_local std::string g_last_error;

void SetError(const char* what) noexcept {
  try {
    g_last_error = what != nullptr ? what : "";
  } catch (...) {
  }
}

// Runs `make`, returning nullptr (and recording the message) if it threw.
template <typename Make>
auto New(Make make) noexcept -> decltype(make()) {
  try {
    return make();
  } catch (const std::exception& e) {
    SetError(e.what());
  } catch (...) {
    SetError("unknown C++ exception");
  }
  return nullptr;
}

// Runs `f`, returning 1 on success and 0 (recording the message) if it threw.
template <typename F>
int Try(F f) noexcept {
  try {
    f();
    return 1;
  } catch (const std::exception& e) {
    SetError(e.what());
  } catch (...) {
    SetError("unknown C++ exception");
  }
  return 0;
}

// Owning handle for temporaries created inside a shim call.
template <typename T, void (*Delete)(T*)>
struct Owned {
  T* p = nullptr;
  explicit Owned(T* ptr) : p(ptr) {}
  Owned(Owned&& other) noexcept : p(other.p) { other.p = nullptr; }
  Owned(const Owned&) = delete;
  Owned& operator=(const Owned&) = delete;
  Owned& operator=(Owned&& other) noexcept {
    std::swap(p, other.p);
    return *this;
  }
  ~Owned() {
    if (p != nullptr) Delete(p);
  }
};

using OwnedMesh = Owned<ManifoldMeshGL64, manifold_delete_meshgl64>;
using OwnedManifold = Owned<ManifoldManifold, manifold_delete_manifold>;
using OwnedManifoldVec = Owned<ManifoldManifoldVec, manifold_delete_manifold_vec>;
using OwnedCrossVec =
    Owned<ManifoldCrossSectionVec, manifold_delete_cross_section_vec>;
using OwnedSimplePolygon =
    Owned<ManifoldSimplePolygon, manifold_delete_simple_polygon>;
using OwnedPolygons = Owned<ManifoldPolygons, manifold_delete_polygons>;
using OwnedBox = Owned<ManifoldBox, manifold_delete_box>;
using OwnedRect = Owned<ManifoldRect, manifold_delete_rect>;

// Takes ownership of `m` and returns it with the finest precision: built
// shapes and hulls would otherwise get float precision (about 1.2e-7 of their
// size), and booleans would merge features that small.
ManifoldManifold* Exact(ManifoldManifold* m) {
  OwnedManifold owned(m);
  return manifold_with_precision(owned.p, MANIFOLD_MIN_RELATIVE_PRECISION);
}

// Quality for `segments` per full circle; below 3, Manifold's default.
struct Quality {
  ManifoldCircularQuality q{};
  bool set;
  explicit Quality(int segments) : set(segments >= 3) { q.segments = segments; }
  const ManifoldCircularQuality* get() const { return set ? &q : nullptr; }
};

// Copies `ms[0..n]` into a temporary manifoldc vector (cheap: shared nodes).
OwnedManifoldVec ManifoldVec(ManifoldManifold* const* ms, size_t n) {
  OwnedManifoldVec vec(manifold_manifold_empty_vec());
  manifold_manifold_vec_reserve(vec.p, n);
  for (size_t i = 0; i < n; ++i) manifold_manifold_vec_push_back(vec.p, ms[i]);
  return vec;
}

OwnedCrossVec CrossVec(ManifoldCrossSection* const* css, size_t n) {
  OwnedCrossVec vec(manifold_cross_section_empty_vec());
  manifold_cross_section_vec_reserve(vec.p, n);
  for (size_t i = 0; i < n; ++i) {
    manifold_cross_section_vec_push_back(vec.p, css[i]);
  }
  return vec;
}

// `pts` holds all contours back to back; `lens[i]` is the point count of
// contour i. With `reverse` set, every contour is reversed.
OwnedPolygons Polygons(const ManifoldVec2* pts, const size_t* lens, size_t n,
                       bool reverse = false) {
  std::vector<OwnedSimplePolygon> contours;
  std::vector<const ManifoldSimplePolygon*> raw;
  contours.reserve(n);
  raw.reserve(n);
  for (size_t i = 0; i < n; ++i) {
    std::vector<ManifoldVec2> contour(pts, pts + lens[i]);
    if (reverse) std::reverse(contour.begin(), contour.end());
    contours.emplace_back(manifold_simple_polygon(contour.data(), lens[i]));
    raw.push_back(contours.back().p);
    pts += lens[i];
  }
  return OwnedPolygons(manifold_polygons(raw.data(), n));
}

// `pts` holds x, y pairs of all contours back to back; `lens[i]` is the
// point count of contour i.
Clipper2Lib::Paths64 ToPaths64(const int64_t* pts, const size_t* lens,
                               size_t n) {
  Clipper2Lib::Paths64 paths;
  paths.reserve(n);
  size_t k = 0;
  for (size_t i = 0; i < n; ++i) {
    Clipper2Lib::Path64 path;
    path.reserve(lens[i]);
    for (size_t j = 0; j < lens[i]; ++j, k += 2) {
      path.emplace_back(pts[k], pts[k + 1]);
    }
    paths.push_back(std::move(path));
  }
  return paths;
}

MshimPaths64* NewPaths(Clipper2Lib::Paths64&& paths) {
  return new MshimPaths64{std::move(paths)};
}

}  // namespace

extern "C" {

const char* mshim_last_error(void) noexcept { return g_last_error.c_str(); }

// ---------------------------------------------------------------------------
// Manifold: lifetime and construction

void mshim_delete_manifold(ManifoldManifold* m) noexcept {
  manifold_delete_manifold(m);
}

ManifoldManifold* mshim_manifold_empty(void) noexcept {
  return New([&] { return manifold_empty(); });
}

ManifoldManifold* mshim_manifold_copy(ManifoldManifold* m) noexcept {
  return New([&] { return manifold_copy(m); });
}

// `verts` holds n_verts xyz triples, `tris` n_tris index triples. With
// `merge` set, coincident vertices on open edges are welded first
// (MeshGL64::Merge).
ManifoldManifold* mshim_manifold_of_mesh(const double* verts, size_t n_verts,
                                         const uint64_t* tris, size_t n_tris,
                                         int merge) noexcept {
  return New([&] {
    OwnedMesh mesh(manifold_meshgl64(verts, n_verts, 3, tris, n_tris));
    if (merge != 0) {
      mesh = OwnedMesh(manifold_meshgl64_merge(mesh.p, 0));
    }
    OwnedManifold solid(manifold_of_meshgl64(mesh.p));
    return manifold_remove_degenerates(solid.p);
  });
}

ManifoldManifold* mshim_manifold_cube(double x, double y, double z,
                                      int center) noexcept {
  return New([&] {
    return Exact(manifold_cube(x, y, z, center));
  });
}

ManifoldManifold* mshim_manifold_sphere(double radius, int segments) noexcept {
  return New([&] {
    return Exact(manifold_sphere(radius, Quality(segments).get()));
  });
}

ManifoldManifold* mshim_manifold_cylinder(double height, double radius_low,
                                          double radius_high, int segments,
                                          int center) noexcept {
  return New([&] {
    return Exact(manifold_cylinder(height, radius_low, radius_high,
                                   Quality(segments).get(), center));
  });
}

// ---------------------------------------------------------------------------
// Manifold: booleans, hulls, minkowski

ManifoldManifold* mshim_manifold_boolean(ManifoldManifold* a,
                                         ManifoldManifold* b,
                                         int op) noexcept {
  return New([&] {
    return manifold_boolean(a, b, static_cast<ManifoldOpType>(op));
  });
}

ManifoldManifold* mshim_manifold_batch_boolean(ManifoldManifold* const* ms,
                                               size_t n, int op) noexcept {
  return New([&] {
    OwnedManifoldVec vec = ManifoldVec(ms, n);
    return manifold_batch_boolean(vec.p, static_cast<ManifoldOpType>(op));
  });
}

ManifoldManifold* mshim_manifold_hull(ManifoldManifold* m) noexcept {
  return New([&] { return manifold_hull(m); });
}

ManifoldManifold* mshim_manifold_batch_hull(ManifoldManifold* const* ms,
                                            size_t n) noexcept {
  return New([&] {
    OwnedManifoldVec vec = ManifoldVec(ms, n);
    return manifold_batch_hull(vec.p);
  });
}

ManifoldManifold* mshim_manifold_hull_pts(const ManifoldVec3* pts,
                                          size_t n) noexcept {
  return New([&] {
    return Exact(manifold_hull_pts(pts, n));
  });
}

ManifoldManifold* mshim_manifold_minkowski_sum(ManifoldManifold* a,
                                               ManifoldManifold* b) noexcept {
  return New([&] { return manifold_minkowski_sum(a, b); });
}

ManifoldManifold* mshim_manifold_minkowski_difference(
    ManifoldManifold* a, ManifoldManifold* b) noexcept {
  return New([&] {
    return manifold_minkowski_difference(a, b);
  });
}

// ---------------------------------------------------------------------------
// Manifold: transforms

// `c` is a column-major 3x4 matrix (12 doubles: x axis, y axis, z axis,
// translation).
ManifoldManifold* mshim_manifold_transform(ManifoldManifold* m,
                                           const double* c) noexcept {
  return New([&] {
    return manifold_transform(m, c[0], c[1], c[2], c[3], c[4], c[5], c[6],
                              c[7], c[8], c[9], c[10], c[11]);
  });
}

ManifoldManifold* mshim_manifold_translate(ManifoldManifold* m, double x,
                                           double y, double z) noexcept {
  return New([&] { return manifold_translate(m, x, y, z); });
}

ManifoldManifold* mshim_manifold_scale(ManifoldManifold* m, double x, double y,
                                       double z) noexcept {
  return New([&] { return manifold_scale(m, x, y, z); });
}

ManifoldManifold* mshim_manifold_rotate(ManifoldManifold* m, double x, double y,
                                        double z) noexcept {
  return New([&] { return manifold_rotate(m, x, y, z); });
}

ManifoldManifold* mshim_manifold_mirror(ManifoldManifold* m, double nx,
                                        double ny, double nz) noexcept {
  return New([&] { return manifold_mirror(m, nx, ny, nz); });
}

// ---------------------------------------------------------------------------
// Manifold: splitting and decomposition

// Writes two new manifolds into `first` / `second`; returns 0 on failure
// (nothing is allocated then).
int mshim_manifold_split_by_plane(ManifoldManifold* m, double nx, double ny,
                                  double nz, double offset,
                                  ManifoldManifold** first,
                                  ManifoldManifold** second) noexcept {
  return Try([&] {
    ManifoldManifoldPair pair = manifold_split_by_plane(m, nx, ny, nz, offset);
    *first = pair.first;
    *second = pair.second;
  });
}

int mshim_manifold_split(ManifoldManifold* a, ManifoldManifold* b,
                         ManifoldManifold** first,
                         ManifoldManifold** second) noexcept {
  return Try([&] {
    ManifoldManifoldPair pair = manifold_split(a, b);
    *first = pair.first;
    *second = pair.second;
  });
}

ManifoldManifold* mshim_manifold_trim_by_plane(ManifoldManifold* m, double nx,
                                               double ny, double nz,
                                               double offset) noexcept {
  return New([&] {
    return manifold_trim_by_plane(m, nx, ny, nz, offset);
  });
}

ManifoldManifoldVec* mshim_manifold_decompose(ManifoldManifold* m) noexcept {
  return New([&] { return manifold_decompose(m); });
}

size_t mshim_manifold_vec_length(ManifoldManifoldVec* v) noexcept {
  return manifold_manifold_vec_length(v);
}

ManifoldManifold* mshim_manifold_vec_get(ManifoldManifoldVec* v,
                                         size_t i) noexcept {
  return New([&] { return manifold_manifold_vec_get(v, i); });
}

void mshim_delete_manifold_vec(ManifoldManifoldVec* v) noexcept {
  manifold_delete_manifold_vec(v);
}

// ---------------------------------------------------------------------------
// Manifold: queries (these force evaluation of pending booleans)

int mshim_manifold_status(ManifoldManifold* m, int* out) noexcept {
  return Try([&] { *out = static_cast<int>(manifold_status(m)); });
}

int mshim_manifold_is_empty(ManifoldManifold* m, int* out) noexcept {
  return Try([&] { *out = manifold_is_empty(m); });
}

int mshim_manifold_num_vert(ManifoldManifold* m, size_t* out) noexcept {
  return Try([&] { *out = manifold_num_vert(m); });
}

int mshim_manifold_num_edge(ManifoldManifold* m, size_t* out) noexcept {
  return Try([&] { *out = manifold_num_edge(m); });
}

int mshim_manifold_num_tri(ManifoldManifold* m, size_t* out) noexcept {
  return Try([&] { *out = manifold_num_tri(m); });
}

int mshim_manifold_genus(ManifoldManifold* m, int* out) noexcept {
  return Try([&] { *out = manifold_genus(m); });
}

int mshim_manifold_volume(ManifoldManifold* m, double* out) noexcept {
  return Try([&] { *out = manifold_volume(m); });
}

int mshim_manifold_surface_area(ManifoldManifold* m, double* out) noexcept {
  return Try([&] { *out = manifold_surface_area(m); });
}

int mshim_manifold_epsilon(ManifoldManifold* m, double* out) noexcept {
  return Try([&] { *out = manifold_epsilon(m); });
}

// Writes min xyz then max xyz into `out[6]`.
int mshim_manifold_bounds(ManifoldManifold* m, double* out) noexcept {
  return Try([&] {
    OwnedBox box(manifold_bounding_box(m));
    ManifoldVec3 lo = manifold_box_min(box.p);
    ManifoldVec3 hi = manifold_box_max(box.p);
    out[0] = lo.x;
    out[1] = lo.y;
    out[2] = lo.z;
    out[3] = hi.x;
    out[4] = hi.y;
    out[5] = hi.z;
  });
}

// ---------------------------------------------------------------------------
// Manifold: mesh output

ManifoldMeshGL64* mshim_manifold_get_mesh(ManifoldManifold* m) noexcept {
  return New([&] { return manifold_get_meshgl64(m); });
}

size_t mshim_mesh_num_prop(ManifoldMeshGL64* mesh) noexcept {
  return manifold_meshgl64_num_prop(mesh);
}

size_t mshim_mesh_vert_properties_len(ManifoldMeshGL64* mesh) noexcept {
  return manifold_meshgl64_vert_properties_length(mesh);
}

size_t mshim_mesh_tri_len(ManifoldMeshGL64* mesh) noexcept {
  return manifold_meshgl64_tri_length(mesh);
}

// Copies vertProperties into `props` and triVerts into `tris`, which must
// hold the lengths reported above.
int mshim_mesh_copy_out(ManifoldMeshGL64* mesh, double* props,
                        uint64_t* tris) noexcept {
  return Try([&] {
    std::copy_n(manifold_meshgl64_vert_properties(mesh),
                manifold_meshgl64_vert_properties_length(mesh), props);
    std::copy_n(manifold_meshgl64_tri_verts(mesh),
                manifold_meshgl64_tri_length(mesh), tris);
  });
}

void mshim_delete_mesh(ManifoldMeshGL64* mesh) noexcept {
  manifold_delete_meshgl64(mesh);
}

size_t mshim_mesh_num_run(ManifoldMeshGL64* mesh) noexcept {
  return manifold_meshgl64_run_original_id_length(mesh);
}

// Copies runIndex (num_run + 1 entries, offsets into triVerts) and
// runOriginalID (num_run entries).
int mshim_mesh_copy_runs(ManifoldMeshGL64* mesh, uint64_t* run_index,
                         uint32_t* run_original_id) noexcept {
  return Try([&] {
    std::copy_n(manifold_meshgl64_run_index(mesh),
                manifold_meshgl64_run_index_length(mesh), run_index);
    std::copy_n(manifold_meshgl64_run_original_id(mesh),
                manifold_meshgl64_run_original_id_length(mesh),
                run_original_id);
  });
}

// ---------------------------------------------------------------------------
// Manifold: mesh relations

ManifoldManifold* mshim_manifold_as_original(ManifoldManifold* m) noexcept {
  return New([&] { return manifold_as_original(m, -1); });
}

int mshim_manifold_original_id(ManifoldManifold* m, int* out) noexcept {
  return Try([&] { *out = manifold_original_id(m); });
}

// ---------------------------------------------------------------------------
// Triangulation

// `pts` holds all contours back to back; `lens[i]` is the point count of
// contour i. Triangle indices refer to that concatenated point list.
ManifoldTriangulation* mshim_triangulate(const ManifoldVec2* pts,
                                         const size_t* lens, size_t n,
                                         double epsilon) noexcept {
  return New([&] {
    OwnedPolygons polys = Polygons(pts, lens, n);
    return manifold_triangulate(polys.p, epsilon);
  });
}

size_t mshim_triangulation_num_tri(ManifoldTriangulation* t) noexcept {
  return manifold_triangulation_num_tri(t);
}

// Copies 3 * num_tri vertex indices into `out`.
int mshim_triangulation_copy_out(ManifoldTriangulation* t, int* out) noexcept {
  return Try([&] {
    std::copy_n(manifold_triangulation_tri_verts(t),
                3 * manifold_triangulation_num_tri(t), out);
  });
}

void mshim_delete_triangulation(ManifoldTriangulation* t) noexcept {
  manifold_delete_triangulation(t);
}

// ---------------------------------------------------------------------------
// Clipper2 on integer coordinates (the caller chooses the scale)

// Boolean of `subject` and `clip` paths (`op`: Clipper2 ClipType, `fill`:
// FillRule). Outlines come out counter-clockwise, holes clockwise.
MshimPaths64* mshim_clip_boolean(const int64_t* subj_pts,
                                 const size_t* subj_lens, size_t n_subj,
                                 const int64_t* clip_pts,
                                 const size_t* clip_lens, size_t n_clip,
                                 int op, int fill,
                                 int preserve_collinear) noexcept {
  MshimPaths64* out = nullptr;
  int ok = Try([&] {
    Clipper2Lib::Clipper64 clipper;
    clipper.PreserveCollinear(preserve_collinear != 0);
    clipper.AddSubject(ToPaths64(subj_pts, subj_lens, n_subj));
    if (n_clip > 0) clipper.AddClip(ToPaths64(clip_pts, clip_lens, n_clip));
    Clipper2Lib::Paths64 result;
    clipper.Execute(static_cast<Clipper2Lib::ClipType>(op),
                    static_cast<Clipper2Lib::FillRule>(fill), result);
    out = NewPaths(std::move(result));
  });
  return ok != 0 ? out : nullptr;
}

// Offsets paths (`join`: Clipper2 JoinType, `end`: Clipper2 EndType).
MshimPaths64* mshim_clip_offset(const int64_t* pts, const size_t* lens,
                                size_t n, double delta, int join, int end,
                                double miter_limit,
                                double arc_tolerance) noexcept {
  MshimPaths64* out = nullptr;
  int ok = Try([&] {
    Clipper2Lib::ClipperOffset offset(miter_limit, arc_tolerance);
    offset.AddPaths(ToPaths64(pts, lens, n),
                    static_cast<Clipper2Lib::JoinType>(join),
                    static_cast<Clipper2Lib::EndType>(end));
    Clipper2Lib::Paths64 result;
    offset.Execute(delta, result);
    out = NewPaths(std::move(result));
  });
  return ok != 0 ? out : nullptr;
}

// Minkowski sum of a closed `pattern` polygon along a closed `path`.
MshimPaths64* mshim_clip_minkowski(const int64_t* pattern, size_t n_pattern,
                                   const int64_t* path,
                                   size_t n_path) noexcept {
  MshimPaths64* out = nullptr;
  int ok = Try([&] {
    Clipper2Lib::Paths64 a = ToPaths64(pattern, &n_pattern, 1);
    Clipper2Lib::Paths64 b = ToPaths64(path, &n_path, 1);
    out = NewPaths(Clipper2Lib::MinkowskiSum(a[0], b[0], true));
  });
  return ok != 0 ? out : nullptr;
}

size_t mshim_paths64_len(MshimPaths64* ps) noexcept { return ps->paths.size(); }

size_t mshim_paths64_contour_len(MshimPaths64* ps, size_t i) noexcept {
  return ps->paths[i].size();
}

// Copies x, y pairs of all contours into `out`.
void mshim_paths64_copy_out(MshimPaths64* ps, int64_t* out) noexcept {
  size_t k = 0;
  for (const auto& path : ps->paths) {
    for (const auto& p : path) {
      out[k++] = p.x;
      out[k++] = p.y;
    }
  }
}

void mshim_delete_paths64(MshimPaths64* ps) noexcept { delete ps; }

// ---------------------------------------------------------------------------
// Manifold <-> CrossSection

ManifoldCrossSection* mshim_manifold_slice(ManifoldManifold* m,
                                           double height) noexcept {
  return New([&] {
    OwnedPolygons polys(manifold_slice(m, height));
    return manifold_cross_section_of_polygons(polys.p);
  });
}

ManifoldCrossSection* mshim_manifold_project(ManifoldManifold* m) noexcept {
  return New([&] {
    OwnedPolygons polys(manifold_project(m));
    return manifold_cross_section_of_polygons(polys.p);
  });
}

ManifoldManifold* mshim_manifold_extrude(ManifoldCrossSection* cs,
                                         double height, int divisions,
                                         double twist_degrees, double scale_x,
                                         double scale_y) noexcept {
  return New([&] {
    OwnedPolygons polys(manifold_cross_section_to_polygons(cs));
    return Exact(manifold_extrude(polys.p, height, divisions, twist_degrees,
                            scale_x, scale_y));
  });
}

ManifoldManifold* mshim_manifold_revolve(ManifoldCrossSection* cs,
                                         int segments,
                                         double revolve_degrees) noexcept {
  return New([&] {
    OwnedPolygons polys(manifold_cross_section_to_polygons(cs));
    // `segments` counts the divisions of the arc, not of the full circle.
    if (segments < 3) {
      return Exact(manifold_revolve(polys.p, nullptr, revolve_degrees));
    }
    ManifoldCircularQuality quality =
        manifold_circular_quality_for_divisions(segments, revolve_degrees);
    return Exact(manifold_revolve(polys.p, &quality, revolve_degrees));
  });
}

// ---------------------------------------------------------------------------
// CrossSection: lifetime and construction

void mshim_delete_cross(ManifoldCrossSection* cs) noexcept {
  manifold_delete_cross_section(cs);
}

ManifoldCrossSection* mshim_cross_empty(void) noexcept {
  return New([&] { return manifold_cross_section_empty(); });
}

ManifoldCrossSection* mshim_cross_copy(ManifoldCrossSection* cs) noexcept {
  return New([&] { return manifold_cross_section_copy(cs); });
}

// `pts` holds all contours back to back; `lens[i]` is the point count of
// contour i.
ManifoldCrossSection* mshim_cross_of_polygons(const ManifoldVec2* pts,
                                              const size_t* lens, size_t n,
                                              int fill_rule) noexcept {
  return New([&] {
    // Clipper2's FillRule: even-odd, non-zero, positive, negative.
    OwnedPolygons polys = Polygons(pts, lens, n, fill_rule == 3);
    switch (fill_rule) {
      case 0:
        return manifold_cross_section_even_odd_polygons(polys.p);
      case 1:
        return manifold_cross_section_non_zero_polygons(polys.p);
      default:
        return manifold_cross_section_of_polygons(polys.p);
    }
  });
}

ManifoldCrossSection* mshim_cross_square(double x, double y,
                                         int center) noexcept {
  return New([&] {
    return manifold_cross_section_square(x, y, center);
  });
}

ManifoldCrossSection* mshim_cross_circle(double radius, int segments) noexcept {
  return New([&] {
    return manifold_cross_section_circle(radius, Quality(segments).get());
  });
}

// ---------------------------------------------------------------------------
// CrossSection: booleans and hulls

ManifoldCrossSection* mshim_cross_boolean(ManifoldCrossSection* a,
                                          ManifoldCrossSection* b,
                                          int op) noexcept {
  return New([&] {
    return manifold_cross_section_boolean(a, b,
                                          static_cast<ManifoldOpType>(op));
  });
}

ManifoldCrossSection* mshim_cross_batch_boolean(
    ManifoldCrossSection* const* css, size_t n, int op) noexcept {
  return New([&] {
    OwnedCrossVec vec = CrossVec(css, n);
    return manifold_cross_section_batch_boolean(vec.p, static_cast<ManifoldOpType>(op));
  });
}

ManifoldCrossSection* mshim_cross_hull(ManifoldCrossSection* cs) noexcept {
  return New([&] { return manifold_cross_section_hull(cs); });
}

ManifoldCrossSection* mshim_cross_batch_hull(ManifoldCrossSection* const* css,
                                             size_t n) noexcept {
  return New([&] {
    OwnedCrossVec vec = CrossVec(css, n);
    return manifold_cross_section_batch_hull(vec.p);
  });
}

ManifoldCrossSection* mshim_cross_hull_pts(const ManifoldVec2* pts,
                                           size_t n) noexcept {
  return New([&] {
    OwnedSimplePolygon poly(manifold_simple_polygon(pts, n));
    return manifold_cross_section_hull_simple_polygon(poly.p);
  });
}

// ---------------------------------------------------------------------------
// CrossSection: transforms and offsets

// `c` is a column-major 2x3 matrix (6 doubles: x axis, y axis, translation).
ManifoldCrossSection* mshim_cross_transform(ManifoldCrossSection* cs,
                                            const double* c) noexcept {
  return New([&] {
    return manifold_cross_section_transform(cs, c[0], c[1], c[2], c[3],
                                            c[4], c[5]);
  });
}

ManifoldCrossSection* mshim_cross_translate(ManifoldCrossSection* cs, double x,
                                            double y) noexcept {
  return New([&] {
    return manifold_cross_section_translate(cs, x, y);
  });
}

ManifoldCrossSection* mshim_cross_scale(ManifoldCrossSection* cs, double x,
                                        double y) noexcept {
  return New([&] {
    return manifold_cross_section_scale(cs, x, y);
  });
}

ManifoldCrossSection* mshim_cross_rotate(ManifoldCrossSection* cs,
                                         double degrees) noexcept {
  return New([&] {
    return manifold_cross_section_rotate(cs, degrees);
  });
}

ManifoldCrossSection* mshim_cross_mirror(ManifoldCrossSection* cs, double ax,
                                         double ay) noexcept {
  return New([&] {
    return manifold_cross_section_mirror(cs, ax, ay);
  });
}

ManifoldCrossSection* mshim_cross_offset(ManifoldCrossSection* cs,
                                         double delta, int join_type,
                                         double miter_limit,
                                         int segments) noexcept {
  return New([&] {
    return manifold_cross_section_offset(cs, delta, static_cast<ManifoldJoinType>(join_type), miter_limit,
        Quality(segments).get());
  });
}

ManifoldCrossSection* mshim_cross_simplify(ManifoldCrossSection* cs,
                                           double epsilon) noexcept {
  return New([&] {
    return manifold_cross_section_simplify(cs, epsilon);
  });
}

// ---------------------------------------------------------------------------
// CrossSection: queries

int mshim_cross_area(ManifoldCrossSection* cs, double* out) noexcept {
  return Try([&] { *out = manifold_cross_section_area(cs); });
}

int mshim_cross_num_vert(ManifoldCrossSection* cs, size_t* out) noexcept {
  return Try([&] { *out = manifold_cross_section_num_vert(cs); });
}

int mshim_cross_num_contour(ManifoldCrossSection* cs, size_t* out) noexcept {
  return Try([&] { *out = manifold_cross_section_num_contour(cs); });
}

int mshim_cross_is_empty(ManifoldCrossSection* cs, int* out) noexcept {
  return Try([&] { *out = manifold_cross_section_is_empty(cs); });
}

// Writes min xy then max xy into `out[4]`.
int mshim_cross_bounds(ManifoldCrossSection* cs, double* out) noexcept {
  return Try([&] {
    OwnedRect rect(manifold_cross_section_bounds(cs));
    ManifoldVec2 lo = manifold_rect_min(rect.p);
    ManifoldVec2 hi = manifold_rect_max(rect.p);
    out[0] = lo.x;
    out[1] = lo.y;
    out[2] = hi.x;
    out[3] = hi.y;
  });
}

// ---------------------------------------------------------------------------
// CrossSection: polygon output

ManifoldPolygons* mshim_cross_to_polygons(ManifoldCrossSection* cs) noexcept {
  return New([&] {
    return manifold_cross_section_to_polygons(cs);
  });
}

size_t mshim_polygons_len(ManifoldPolygons* ps) noexcept {
  return manifold_polygons_length(ps);
}

size_t mshim_polygons_contour_len(ManifoldPolygons* ps, size_t i) noexcept {
  return manifold_polygons_simple_length(ps, i);
}

// Copies all points, contour after contour, into `out`, which must hold the
// sum of the contour lengths.
void mshim_polygons_copy_out(ManifoldPolygons* ps, ManifoldVec2* out) noexcept {
  size_t k = 0;
  size_t n = manifold_polygons_length(ps);
  for (size_t i = 0; i < n; ++i) {
    size_t len = manifold_polygons_simple_length(ps, i);
    for (size_t j = 0; j < len; ++j) {
      out[k++] = manifold_polygons_get_point(ps, i, j);
    }
  }
}

void mshim_delete_polygons(ManifoldPolygons* ps) noexcept {
  manifold_delete_polygons(ps);
}

}  // extern "C"
