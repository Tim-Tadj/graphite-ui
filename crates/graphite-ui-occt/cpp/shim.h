// The shim's side of the bridge: OCCT types stay behind `Shape`.
#pragma once
#include <TopoDS_Shape.hxx>
#include <exception>
#include <memory>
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

struct Faces;
struct Polylines;
struct Extent;

std::unique_ptr<Shape> read_step(rust::Str path);
std::unique_ptr<Shape> read_brep(rust::Str path);
void write_brep(const Shape &shape, rust::Str path);
std::unique_ptr<Shape> make_box(double x, double y, double z, double dx, double dy, double dz);
std::unique_ptr<Shape> make_cylinder(double x, double y, double z, double radius, double height);
std::unique_ptr<Shape> make_sphere(double x, double y, double z, double radius);
std::unique_ptr<Shape> boolean(const Shape &a, const Shape &b, uint8_t op);
uint32_t count(const Shape &shape, uint8_t kind);
Extent extent(const Shape &shape, uint8_t kind, uint32_t index);
double volume(const Shape &shape);
bool is_valid(const Shape &shape);
Faces tessellate(const Shape &shape, double deflection, double angle);
Polylines edges(const Shape &shape, double deflection, double angle);
rust::Vec<double> vertices(const Shape &shape);
Polylines section(const Shape &shape, double a, double b, double c, double d, double deflection);

}  // namespace graphite_occt
