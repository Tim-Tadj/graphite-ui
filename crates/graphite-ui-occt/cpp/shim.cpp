// Every call takes and returns plain data; topology indices are positions in
// TopExp::MapShapes order, which depends only on the shape, so they are
// stable across tessellations.
#include "graphite-ui-occt/cpp/shim.h"
#include "graphite-ui-occt/src/ffi.rs.h"

#include <BRepAdaptor_Curve.hxx>
#include <BRepAlgoAPI_Common.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepAlgoAPI_Fuse.hxx>
#include <BRepAlgoAPI_Section.hxx>
#include <BRepBndLib.hxx>
#include <BRepBuilderAPI_Copy.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepGProp.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepPrimAPI_MakeBox.hxx>
#include <BRepPrimAPI_MakeCylinder.hxx>
#include <BRepPrimAPI_MakeSphere.hxx>
#include <BRepTools.hxx>
#include <BRep_Builder.hxx>
#include <BRep_Tool.hxx>
#include <Bnd_Box.hxx>
#include <GCPnts_TangentialDeflection.hxx>
#include <GProp_GProps.hxx>
#include <IFSelect_ReturnStatus.hxx>
#include <Poly_Triangulation.hxx>
#include <STEPControl_Reader.hxx>
#include <TopExp.hxx>
#include <TopExp_Explorer.hxx>
#include <TopTools_ShapeMapHasher.hxx>
#include <TopoDS.hxx>
#include <gp_Pln.hxx>

#include <sstream>
#include <stdexcept>
#include <string>

namespace graphite_occt {
namespace {

using ShapeMap = NCollection_IndexedMap<TopoDS_Shape, TopTools_ShapeMapHasher>;

TopAbs_ShapeEnum kind_of(uint8_t kind) {
  switch (kind) {
    case 0: return TopAbs_FACE;
    case 1: return TopAbs_EDGE;
    default: return TopAbs_VERTEX;
  }
}

ShapeMap map_of(const TopoDS_Shape &shape, uint8_t kind) {
  ShapeMap map;
  TopExp::MapShapes(shape, kind_of(kind), map);
  return map;
}

std::unique_ptr<Shape> wrap(const TopoDS_Shape &shape) {
  if (shape.IsNull()) throw std::runtime_error("Open CASCADE made no shape");
  return std::make_unique<Shape>(Shape{shape});
}

void push(rust::Vec<double> &out, const gp_Pnt &p) {
  out.push_back(p.X());
  out.push_back(p.Y());
  out.push_back(p.Z());
}

void discretize(const TopoDS_Edge &edge, double deflection, double angle, rust::Vec<double> &out) {
  BRepAdaptor_Curve curve(edge);
  GCPnts_TangentialDeflection points(curve, angle, deflection);
  for (int i = 1; i <= points.NbPoints(); ++i) push(out, points.Value(i));
}

}  // namespace

std::unique_ptr<Shape> read_step(rust::Str path) {
  const std::string file(path);
  STEPControl_Reader reader;
  if (reader.ReadFile(file.c_str()) != IFSelect_RetDone)
    throw std::runtime_error("cannot read the STEP file " + file);
  reader.TransferRoots();
  return wrap(reader.OneShape());
}

std::unique_ptr<Shape> read_brep(rust::Str path) {
  const std::string file(path);
  TopoDS_Shape shape;
  BRep_Builder builder;
  if (!BRepTools::Read(shape, file.c_str(), builder))
    throw std::runtime_error("cannot read the BREP file " + file);
  return wrap(shape);
}

void write_brep(const Shape &shape, rust::Str path) {
  const std::string file(path);
  if (!BRepTools::Write(shape.shape, file.c_str()))
    throw std::runtime_error("cannot write the BREP file " + file);
}

std::unique_ptr<Shape> make_box(double x, double y, double z, double dx, double dy, double dz) {
  return wrap(BRepPrimAPI_MakeBox(gp_Pnt(x, y, z), dx, dy, dz).Shape());
}

std::unique_ptr<Shape> make_cylinder(double x, double y, double z, double radius, double height) {
  gp_Ax2 axis(gp_Pnt(x, y, z), gp::DZ());
  return wrap(BRepPrimAPI_MakeCylinder(axis, radius, height).Shape());
}

std::unique_ptr<Shape> make_sphere(double x, double y, double z, double radius) {
  return wrap(BRepPrimAPI_MakeSphere(gp_Pnt(x, y, z), radius).Shape());
}

std::unique_ptr<Shape> boolean(const Shape &a, const Shape &b, uint8_t op) {
  NCollection_List<TopoDS_Shape> arguments, tools;
  arguments.Append(a.shape);
  tools.Append(b.shape);
  auto run = [&](BRepAlgoAPI_BooleanOperation &algo) {
    algo.SetArguments(arguments);
    algo.SetTools(tools);
    algo.SetNonDestructive(true);
    algo.SetRunParallel(true);
    algo.Build();
    if (!algo.IsDone() || algo.HasErrors()) {
      std::ostringstream reason;
      algo.DumpErrors(reason);
      throw std::runtime_error(reason.str().empty() ? "the boolean failed" : reason.str());
    }
    return wrap(algo.Shape());
  };
  switch (op) {
    case 0: { BRepAlgoAPI_Fuse algo; return run(algo); }
    case 1: { BRepAlgoAPI_Cut algo; return run(algo); }
    default: { BRepAlgoAPI_Common algo; return run(algo); }
  }
}

uint32_t count(const Shape &shape, uint8_t kind) {
  return static_cast<uint32_t>(map_of(shape.shape, kind).Extent());
}

Extent extent(const Shape &shape, uint8_t kind, uint32_t index) {
  Extent out{false, 0, 0, 0, 0, 0, 0};
  TopoDS_Shape part = shape.shape;
  if (index != UINT32_MAX) {
    const ShapeMap map = map_of(shape.shape, kind);
    if (index >= static_cast<uint32_t>(map.Extent())) return out;
    part = map.FindKey(static_cast<int>(index) + 1);
  }
  Bnd_Box box;
  BRepBndLib::AddOptimal(part, box, false, false);
  if (box.IsVoid()) return out;
  box.Get(out.min_x, out.min_y, out.min_z, out.max_x, out.max_y, out.max_z);
  out.found = true;
  return out;
}

double volume(const Shape &shape) {
  GProp_GProps props;
  BRepGProp::VolumeProperties(shape.shape, props);
  return props.Mass();
}

bool is_valid(const Shape &shape) { return BRepCheck_Analyzer(shape.shape).IsValid(); }

Faces tessellate(const Shape &shape, double deflection, double angle) {
  // A copy carries its own triangulation, so the caller's shape is never
  // written and each level meshes afresh.
  const TopoDS_Shape copy = BRepBuilderAPI_Copy(shape.shape, false, false).Shape();
  BRepMesh_IncrementalMesh mesher(copy, deflection, false, angle, true);
  Faces out{};
  const ShapeMap faces = map_of(copy, 0);
  for (int i = 1; i <= faces.Extent(); ++i) {
    const TopoDS_Face &face = TopoDS::Face(faces.FindKey(i));
    TopLoc_Location location;
    const auto &triangulation = BRep_Tool::Triangulation(face, location);
    if (triangulation.IsNull() || triangulation->NbTriangles() == 0) {
      ++out.missing;
      continue;
    }
    const gp_Trsf place = location.Transformation();
    const uint32_t base = static_cast<uint32_t>(out.positions.size() / 3);
    for (int n = 1; n <= triangulation->NbNodes(); ++n)
      push(out.positions, triangulation->Node(n).Transformed(place));
    out.starts.push_back(static_cast<uint32_t>(out.triangles.size() / 3));
    out.faces.push_back(static_cast<uint32_t>(i - 1));
    const bool reversed = face.Orientation() == TopAbs_REVERSED;
    for (int t = 1; t <= triangulation->NbTriangles(); ++t) {
      int a, b, c;
      triangulation->Triangle(t).Get(a, b, c);
      if (reversed) std::swap(b, c);
      for (int corner : {a, b, c}) out.triangles.push_back(base + static_cast<uint32_t>(corner - 1));
    }
  }
  return out;
}

Polylines edges(const Shape &shape, double deflection, double angle) {
  Polylines out{};
  const ShapeMap edges = map_of(shape.shape, 1);
  for (int i = 1; i <= edges.Extent(); ++i) {
    const TopoDS_Edge &edge = TopoDS::Edge(edges.FindKey(i));
    if (BRep_Tool::Degenerated(edge)) continue;
    out.starts.push_back(static_cast<uint32_t>(out.points.size() / 3));
    out.ids.push_back(static_cast<uint32_t>(i - 1));
    discretize(edge, deflection, angle, out.points);
  }
  out.starts.push_back(static_cast<uint32_t>(out.points.size() / 3));
  return out;
}

rust::Vec<double> vertices(const Shape &shape) {
  rust::Vec<double> out;
  const ShapeMap vertices = map_of(shape.shape, 2);
  for (int i = 1; i <= vertices.Extent(); ++i)
    push(out, BRep_Tool::Pnt(TopoDS::Vertex(vertices.FindKey(i))));
  return out;
}

Polylines section(const Shape &shape, double a, double b, double c, double d, double deflection) {
  BRepAlgoAPI_Section cut(shape.shape, gp_Pln(a, b, c, d), false);
  cut.ComputePCurveOn1(true);
  cut.Approximation(true);
  cut.SetNonDestructive(true);
  cut.Build();
  if (!cut.IsDone() || cut.HasErrors()) throw std::runtime_error("the section failed");
  const ShapeMap faces = map_of(shape.shape, 0);
  Polylines out{};
  for (TopExp_Explorer it(cut.Shape(), TopAbs_EDGE); it.More(); it.Next()) {
    const TopoDS_Edge &edge = TopoDS::Edge(it.Current());
    TopoDS_Shape face;
    const int found = cut.HasAncestorFaceOn1(edge, face) ? faces.FindIndex(face) : 0;
    out.starts.push_back(static_cast<uint32_t>(out.points.size() / 3));
    out.ids.push_back(found > 0 ? static_cast<uint32_t>(found - 1) : UINT32_MAX);
    discretize(edge, deflection, 0.1, out.points);
  }
  out.starts.push_back(static_cast<uint32_t>(out.points.size() / 3));
  return out;
}

}  // namespace graphite_occt
