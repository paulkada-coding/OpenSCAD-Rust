// Polygon triangulation with the ear clipper of Manifold 3.5.5, the version
// OpenSCAD uses: Manifold 4 picks other diagonals, which changes the shape of
// faces that are not flat.
//
// Compiled together with `vendor/manifold-3.5-triangulator`, with the
// `manifold` and `linalg` namespaces renamed by the build script so that they
// do not clash with those of the kernel. Same conventions as shim.cpp: every
// function is `noexcept`.

#include <cstddef>
#include <exception>
#include <vector>

#include "manifold/polygon.h"

// Defined in shim.cpp.
extern "C" void mshim_set_error(const char* what) noexcept;

struct MshimTriangulation {
  std::vector<manifold::ivec3> triangles;
};

extern "C" {

// `pts` holds the x, y pairs of all contours back to back; `lens[i]` is the
// point count of contour i. Triangle indices refer to that point list.
MshimTriangulation* mshim_triangulate(const double* pts, const size_t* lens,
                                      size_t n, double epsilon) noexcept {
  try {
    manifold::Polygons polygons(n);
    for (size_t i = 0; i < n; ++i) {
      polygons[i].reserve(lens[i]);
      for (size_t j = 0; j < lens[i]; ++j, pts += 2) {
        polygons[i].push_back({pts[0], pts[1]});
      }
    }
    return new MshimTriangulation{manifold::Triangulate(polygons, epsilon)};
  } catch (const std::exception& e) {
    mshim_set_error(e.what());
  } catch (...) {
    mshim_set_error("unknown C++ exception");
  }
  return nullptr;
}

size_t mshim_triangulation_num_tri(const MshimTriangulation* t) noexcept {
  return t->triangles.size();
}

// Copies 3 * num_tri vertex indices into `out`.
void mshim_triangulation_copy_out(const MshimTriangulation* t,
                                  int* out) noexcept {
  for (const auto& tri : t->triangles) {
    for (int k = 0; k < 3; ++k) *out++ = tri[k];
  }
}

void mshim_delete_triangulation(MshimTriangulation* t) noexcept { delete t; }

}  // extern "C"
