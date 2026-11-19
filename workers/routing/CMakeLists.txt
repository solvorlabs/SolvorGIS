cmake_minimum_required(VERSION 3.25)
project(solvor_routing_worker LANGUAGES C CXX)

# The routing worker links Valhalla's library and talks JSON lines over stdio.
# It never uses the upstream HTTP daemon (prime_server), which keeps the same
# code path on Windows, Linux and macOS. See docs/decisions/0004-routing.md.

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

set(VALHALLA_SOURCE_DIR "" CACHE PATH "Path to the pinned Valhalla source checkout")
if(NOT EXISTS "${VALHALLA_SOURCE_DIR}/CMakeLists.txt")
  message(FATAL_ERROR "VALHALLA_SOURCE_DIR must point to a Valhalla checkout (see build.py)")
endif()

# Library-only Valhalla: no services, no HTTP, no graph-building data tools,
# no bindings and no upstream tests. Graph tiles are built on Linux by the
# pipeline and only loaded here.
set(ENABLE_TOOLS OFF CACHE BOOL "" FORCE)
set(ENABLE_DATA_TOOLS OFF CACHE BOOL "" FORCE)
set(ENABLE_SERVICES OFF CACHE BOOL "" FORCE)
set(ENABLE_HTTP OFF CACHE BOOL "" FORCE)
set(ENABLE_PYTHON_BINDINGS OFF CACHE BOOL "" FORCE)
set(ENABLE_NODE_BINDINGS OFF CACHE BOOL "" FORCE)
set(ENABLE_TESTS OFF CACHE BOOL "" FORCE)
set(ENABLE_GEOTIFF OFF CACHE BOOL "" FORCE)
set(ENABLE_CCACHE OFF CACHE BOOL "" FORCE)
set(ENABLE_SINGLE_FILES_WERROR OFF CACHE BOOL "" FORCE)
set(BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
add_subdirectory("${VALHALLA_SOURCE_DIR}" valhalla EXCLUDE_FROM_ALL)

add_executable(solvor-routing-worker src/main.cpp)
target_link_libraries(solvor-routing-worker PRIVATE valhalla)
target_include_directories(solvor-routing-worker PRIVATE
  "${VALHALLA_SOURCE_DIR}"
  "${VALHALLA_SOURCE_DIR}/third_party/rapidjson/include"
  "${CMAKE_CURRENT_BINARY_DIR}/valhalla"
  "${CMAKE_CURRENT_BINARY_DIR}/valhalla/src")
if(MSVC)
  target_compile_options(solvor-routing-worker PRIVATE /utf-8 /bigobj)
  target_compile_definitions(solvor-routing-worker PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN)
endif()

install(TARGETS solvor-routing-worker RUNTIME DESTINATION bin)
