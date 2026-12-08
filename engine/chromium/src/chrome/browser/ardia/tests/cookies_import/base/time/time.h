#pragma once
#include <compare>
#include <cstdint>
#include <limits>
namespace base {
class TimeDelta {
 public:
  static constexpr TimeDelta FromMilliseconds(double ms) {
    TimeDelta delta;
    delta.ms_ = ms;
    return delta;
  }
  constexpr double InMillisecondsF() const { return ms_; }
  auto operator<=>(const TimeDelta&) const = default;

 private:
  double ms_ = 0;
};
constexpr double kMillisecondsPerDay = 24.0 * 60 * 60 * 1000;
constexpr TimeDelta Seconds(int seconds) { return TimeDelta::FromMilliseconds(seconds * 1000.0); }
constexpr TimeDelta Minutes(int minutes) { return TimeDelta::FromMilliseconds(minutes * 60.0 * 1000); }
constexpr TimeDelta Hours(int hours) { return TimeDelta::FromMilliseconds(hours * 60.0 * 60 * 1000); }
constexpr TimeDelta Days(int days) { return TimeDelta::FromMilliseconds(days * kMillisecondsPerDay); }
class Time {
 public:
  static inline double now_ms = 2'000'000'000'000.0;
  static Time Now() { return FromMillisecondsSinceUnixEpoch(now_ms); }
  static Time Max() { return FromMillisecondsSinceUnixEpoch(std::numeric_limits<double>::max()); }
  static Time FromMillisecondsSinceUnixEpoch(double ms) {
    Time time;
    time.ms_ = ms;
    return time;
  }
  double InMillisecondsFSinceUnixEpoch() const { return ms_; }
  bool is_null() const { return ms_ == 0; }
  Time operator+(TimeDelta delta) const { return FromMillisecondsSinceUnixEpoch(ms_ + delta.InMillisecondsF()); }
  Time operator-(TimeDelta delta) const { return FromMillisecondsSinceUnixEpoch(ms_ - delta.InMillisecondsF()); }
  TimeDelta operator-(Time other) const { return TimeDelta::FromMilliseconds(ms_ - other.ms_); }
  auto operator<=>(const Time&) const = default;

 private:
  double ms_ = 0;
};
}
