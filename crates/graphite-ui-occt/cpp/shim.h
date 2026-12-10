// The shim's side of the bridge: OCCT types stay behind `Shape`.
#pragma once
#include <NCollection_DataMap.hxx>
#include <Poly_Triangulation.hxx>
#include <TopTools_ShapeMapHasher.hxx>
#include <TopoDS_Shape.hxx>
#include <exception>
#include <memory>
#include <vector>
#include "rust/cxx.h"

namespace rust {
namespace behavior {
// OCCT's Standard_Failure is a std::exception; anything else is reported too.
template <typename Try, typename Fail>
static void trycatch(Try &&func, Fail &&fail) noexcept try {
  func();
} catch (const std::exception &e) {
  fail(e.what());
} catch (...) {
  fail("Open CASCADE failed");
}
}  // namespace behavior
}  // namespace rust

namespace graphite_occt {

struct Shape {
  TopoDS_Shape shape;
};

// A face's triangulation at one tolerance and angle, or at every one when
// `exact`: a plane bounded by straight edges meshes the same at any.
struct Meshed {
  Handle(Poly_Triangulation) triangulation;
  gp_Trsf place;
  double deflection;
  double angle;
  bool exact;
};

// Keys hold their faces, so a cached face outlives every body that had it.
struct MeshCache {
  NCollection_DataMap<TopoDS_Shape, std::vector<Meshed>, TopTools_ShapeMapHasher> faces;
};

struct Faces;
struct Polylines;
struct Extent;

std::unique_ptr<Shape> read_step(rust::Str path);
std::unique_ptr<Shape> read_brep(rust::Str path);
void write_brep(const Shape &shape, rust::Str path);
std::unique_ptr<Shape> make_box(double x, double y, double z, double dx, double dy, double dz);
std::unique_ptr<Shape> make_cylinder(double x, double y, double z, double radius, double height);
std::unique_ptr<Shape> make_sphere(double x, double y, double z, double radius);
std::unique_ptr<Shape> boolean(const Shape &a, const Shape &b, uint8_t op, rust::Vec<uint32_t> &history);
std::unique_ptr<MeshCache> mesh_cache();
void inherit(const Shape &shape, MeshCache &into, const MeshCache &from);
uint32_t count(const Shape &shape, uint8_t kind);
Extent extent(const Shape &shape, uint8_t kind, uint32_t index);
double volume(const Shape &shape);
bool is_valid(const Shape &shape);
Faces tessellate(const Shape &shape, MeshCache &cache, double deflection, double angle, bool reuse);
Polylines edges(const Shape &shape, double deflection, double angle);
rust::Vec<double> vertices(const Shape &shape);
Polylines section(const Shape &shape, double a, double b, double c, double d, double deflection);

}  // namespace graphite_occt
