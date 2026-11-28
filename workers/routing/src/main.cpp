// Solvor routing worker.
//
// Protocol: one JSON object per line on stdin, one JSON object per line on stdout.
//   request : {"id": "<opaque>", "action": "route|optimized_route|matrix|isochrone|expansion|locate|status",
//              "request": { ...Valhalla request body... }}
//   response: {"id": "<opaque>", "ok": true,  "result": { ... }}
//             {"id": "<opaque>", "ok": false, "error": {"code": "...", "message": "..."}}
// The single command line argument is the path of a Valhalla JSON config whose
// mjolnir.tile_dir / mjolnir.tile_extract points at a prepared graph pack.
// "--version" prints the worker and Valhalla versions as JSON and exits.

#include <valhalla/baldr/rapidjson_utils.h>
#include <valhalla/exceptions.h>
#include <valhalla/midgard/logging.h>
#include <valhalla/tyr/actor.h>
#include <valhalla/valhalla.h>

#include <boost/property_tree/ptree.hpp>

#include <chrono>
#include <cstdio>
#include <exception>
#include <iostream>
#include <string>

#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

namespace {

constexpr const char* kWorkerVersion = "0.1.0";

std::string valhalla_version() {
  return std::to_string(VALHALLA_VERSION_MAJOR) + "." + std::to_string(VALHALLA_VERSION_MINOR) + "." +
         std::to_string(VALHALLA_VERSION_PATCH);
}

std::string json_escape(const std::string& in) {
  std::string out;
  out.reserve(in.size() + 8);
  for (const char c : in) {
    switch (c) {
      case '"': out += "\\\""; break;
      case '\\': out += "\\\\"; break;
      case '\n': out += "\\n"; break;
      case '\r': out += "\\r"; break;
      case '\t': out += "\\t"; break;
      default:
        if (static_cast<unsigned char>(c) < 0x20) {
          char buf[8];
          std::snprintf(buf, sizeof(buf), "\\u%04x", c);
          out += buf;
        } else {
          out += c;
        }
    }
  }
  return out;
}

void write_error(const std::string& id, const std::string& code, const std::string& message) {
  std::cout << "{\"id\":\"" << json_escape(id) << "\",\"ok\":false,\"error\":{\"code\":\""
            << json_escape(code) << "\",\"message\":\"" << json_escape(message) << "\"}}\n"
            << std::flush;
}

}  // namespace

int main(int argc, char** argv) {
#ifdef _WIN32
  _setmode(_fileno(stdin), _O_BINARY);
  _setmode(_fileno(stdout), _O_BINARY);
#endif
  std::ios::sync_with_stdio(false);

  if (argc == 2 && std::string(argv[1]) == "--version") {
    std::cout << "{\"worker\":\"" << kWorkerVersion << "\",\"valhalla\":\"" << valhalla_version()
              << "\"}\n";
    return 0;
  }
  if (argc != 2) {
    std::cerr << "usage: solvor-routing-worker <valhalla-config.json> | --version\n";
    return 2;
  }

  boost::property_tree::ptree config;
  try {
    rapidjson::read_json(argv[1], config);
  } catch (const std::exception& e) {
    std::cerr << "failed to read config: " << e.what() << "\n";
    return 3;
  }

  // stdout carries the JSON-lines protocol: every Valhalla log sink goes to stderr.
  valhalla::midgard::logging::Configure({{"type", "std_err"}, {"color", "false"}});
  for (auto& kv : config) {
    if (kv.second.get_child_optional("logging")) kv.second.put("logging.type", "std_err");
  }
  // Exact one-to-many Dijkstra for matrices. Stock CostMatrix returned a suboptimal
  // A->B cell (cost 102 vs optimum 77.4) on the routing oracle graph; see
  // docs/decisions/0004-routing.md and .build/evidence/proofs/routing-proof.json.
  config.put("thor.source_to_target_algorithm", "timedistancematrix");

  const auto t0 = std::chrono::steady_clock::now();
  valhalla::tyr::actor_t actor(config, true);
  const auto ready_ms =
      std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - t0).count();
  std::cout << "{\"id\":\"ready\",\"ok\":true,\"result\":{\"valhalla\":\"" << valhalla_version()
            << "\",\"startup_ms\":" << ready_ms << "}}\n"
            << std::flush;

  std::string line;
  while (std::getline(std::cin, line)) {
    if (line.empty() || line == "\r") continue;
    std::string id = "unknown";
    try {
      rapidjson::Document doc;
      doc.Parse(line.c_str());
      if (doc.HasParseError() || !doc.IsObject()) {
        write_error(id, "invalid_json", "request line is not a JSON object");
        continue;
      }
      if (doc.HasMember("id") && doc["id"].IsString()) id = doc["id"].GetString();
      if (!doc.HasMember("action") || !doc["action"].IsString() || !doc.HasMember("request") ||
          !doc["request"].IsObject()) {
        write_error(id, "invalid_request", "expected string 'action' and object 'request'");
        continue;
      }
      const std::string action = doc["action"].GetString();
      const std::string body = rapidjson::to_string(doc["request"]);

      const auto start = std::chrono::steady_clock::now();
      std::string result;
      if (action == "route") result = actor.route(body);
      else if (action == "optimized_route") result = actor.optimized_route(body);
      else if (action == "matrix") result = actor.matrix(body);
      else if (action == "isochrone") result = actor.isochrone(body);
      else if (action == "locate") result = actor.locate(body);
      else if (action == "expansion") result = actor.expansion(body);
      else if (action == "status") result = actor.status(body);
      else {
        write_error(id, "unsupported_action", "unsupported action: " + action);
        continue;
      }
      const double elapsed_ms =
          std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - start)
              .count();
      std::cout << "{\"id\":\"" << json_escape(id) << "\",\"ok\":true,\"elapsed_ms\":" << elapsed_ms
                << ",\"result\":" << result << "}\n"
                << std::flush;
    } catch (const valhalla::valhalla_exception_t& e) {
      write_error(id, "valhalla_" + std::to_string(e.code), e.message);
    } catch (const std::exception& e) {
      write_error(id, "internal", e.what());
    }
  }
  return 0;
}
