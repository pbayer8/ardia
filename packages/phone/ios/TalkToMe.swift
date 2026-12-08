import ArdiaBrowser
import ArdiaTalk
import AVFoundation
import Foundation
import Observation
import UIKit

@MainActor
@Observable
final class TalkToMe {
  static let shared = TalkToMe()

  static let onKey = "ArdiaTalkToMeOn"
  static let voiceKey = "ArdiaTalkToMeVoice"
  static let speedKey = "ArdiaTalkToMeSpeed"
  static let modelsOverrideKey = "ArdiaTalkToMeModels"
  static let recordKey = "ArdiaTalkToMeRecord"

  struct Voice: Identifiable, Equatable {
    var id: String
    var accent: String
  }

  static let voices = [
    Voice(id: "Harper", accent: String(localized: "American")),
    Voice(id: "Juniper", accent: String(localized: "American")),
    Voice(id: "Miles", accent: String(localized: "American")),
    Voice(id: "Preston", accent: String(localized: "American")),
    Voice(id: "Maeve", accent: String(localized: "British")),
    Voice(id: "Hugh", accent: String(localized: "British")),
  ]
  static let defaultVoice = "Harper"
  static let speeds: [Double] = [0.8, 0.9, 1, 1.1, 1.25, 1.5]

  var isOn: Bool {
    didSet {
      guard isOn != oldValue else { return }
      UserDefaults.standard.set(isOn, forKey: Self.onKey)
      if isOn { startDownloadIfNeeded() } else { close() }
    }
  }

  var voice: String {
    didSet {
      UserDefaults.standard.set(voice, forKey: Self.voiceKey)
    }
  }

  var speed: Double {
    didSet {
      UserDefaults.standard.set(speed, forKey: Self.speedKey)
      speaker?.rate = Float(speed)
    }
  }

  private(set) var download: TalkToMeDownload = .checking
  private(set) var listening = EarListening()
  private(set) var listeningSessionID: UUID?
  private(set) var isPreparing = false
  private(set) var spokenFraction: Double = 0
  private(set) var sampling: String?

  @ObservationIgnored private let speakerLoad = TalkSpeakerLoad<TalkSpeaker>()
  @ObservationIgnored private var downloadTask: Task<Void, Never>?
  @ObservationIgnored private var downloadID: UUID?
  @ObservationIgnored private let proximity = ProximityFeed()
  @ObservationIgnored private var blocks: [String] = []
  @ObservationIgnored private var answer = ""
  @ObservationIgnored private var startedAtEar = false
  @ObservationIgnored private var countedRead = false
  @ObservationIgnored private let readings = TalkReadings()
  @ObservationIgnored private var overrideRemoved = false
  @ObservationIgnored private let audioSession = TalkAudioSession {
    try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
  }
  @ObservationIgnored private var observers: [NSObjectProtocol] = []
  @ObservationIgnored private var transcript: FileHandle?
  @ObservationIgnored private var transcriptStart = ContinuousClock.now

  private var speaker: TalkSpeaker? { speakerLoad.speaker }

  private init() {
    let defaults = UserDefaults.standard
    isOn = defaults.bool(forKey: Self.onKey)
    let saved = defaults.string(forKey: Self.voiceKey) ?? Self.defaultVoice
    voice = Self.voices.contains { $0.id == saved } ? saved : Self.defaultVoice
    let savedSpeed = defaults.double(forKey: Self.speedKey)
    speed = Self.speeds.contains(savedSpeed) ? savedSpeed : 1
    watchAudio()
    proximity.onChange = { [weak self] near in self?.proximityChanged(near) }
    refresh()
  }

  var isReady: Bool {
    if case .ready = download { return true }
    return false
  }

  var isNear: Bool { listening.isNear }

  func offersListening(_ session: ResearchSession) -> Bool {
    isOn && isReady && session.phase == .done && SpokenAnswer.isReadable(session.answer)
  }

  func isListening(to session: ResearchSession) -> Bool {
    listeningSessionID == session.id
  }

  func refresh() {
    guard downloadTask == nil else { return }
    if let override = overrideDirectory() {
      download = .ready(bytes: Self.folderSize(override))
      return
    }
    if case .failed = download { return }
    if let installed = VoiceDownload.installed() {
      download = .ready(bytes: Self.folderSize(installed))
      if isOn, speaker == nil { prepareSpeaker() }
      return
    }
    VoiceDownload.removeOutdated()
    download = .absent(bytes: VoiceDownload.bytes)
    if isOn { startDownloadIfNeeded() }
  }

  func startDownloadIfNeeded() {
    switch download {
    case .absent, .failed: startDownload()
    case .ready: prepareSpeaker()
    case .checking, .downloading: break
    }
  }

  func startDownload() {
    guard downloadTask == nil, overrideDirectory() == nil else { return }
    let id = UUID()
    downloadID = id
    download = .downloading(0)
    downloadTask = Task { await runDownload(id) }
  }

  func cancelDownload() {
    downloadTask?.cancel()
    downloadTask = nil
    downloadID = nil
    isOn = false
    download = .absent(bytes: VoiceDownload.bytes)
    refresh()
  }

  func removeDownload() {
    close()
    speakerLoad.cancel()
    downloadTask?.cancel()
    downloadTask = nil
    downloadID = nil
    isOn = false
    if overrideDirectory() != nil {
      overrideRemoved = true
      download = .absent(bytes: VoiceDownload.bytes)
      return
    }
    VoiceDownload.remove()
    download = .absent(bytes: VoiceDownload.bytes)
  }

  private func runDownload(_ id: UUID) async {
    let started = ContinuousClock.now
    do {
      try await VoiceDownload.fetch { [weak self] fraction in
        Task { @MainActor in self?.downloaded(fraction, of: id) }
      }
      try Task.checkCancellation()
      guard downloadID == id else { return }
      guard let installed = VoiceDownload.installed() else { throw VoiceDownload.Problem.noModels }
      NSLog("TALKTOME voice installed after %@", "\(ContinuousClock.now - started)")
      downloadTask = nil
      downloadID = nil
      download = .ready(bytes: Self.folderSize(installed))
      BrowseForMeHost.shared.countTalkToMe("voice_downloads")
      if isOn { prepareSpeaker() }
    } catch {
      guard !Task.isCancelled, downloadID == id else { return }
      downloadTask = nil
      downloadID = nil
      NSLog("TALKTOME download failed: %@", String(describing: error))
      BrowseForMeHost.shared.countTalkToMe("download_failed")
      download = .failed(Self.downloadProblem(error))
    }
  }

  private func downloaded(_ fraction: Double, of id: UUID) {
    guard downloadID == id, case .downloading = download else { return }
    download = .downloading(fraction)
  }

  static func downloadProblem(_ error: Error) -> String {
    if (error as? URLError) != nil || (error as NSError).domain == NSURLErrorDomain {
      return String(localized: "Couldn’t download the voice. Check your connection and try again.")
    }
    return String(localized: "Couldn’t download the voice. Try again in a moment.")
  }

  func watch(_ session: ResearchSession) {
    guard isOn, isReady else { return }
    if listeningSessionID != session.id {
      close()
      listeningSessionID = session.id
      listening = EarListening()
      startedAtEar = false
      countedRead = false
      spokenFraction = 0
      prepareSpeaker()
      proximity.start()
    }
    answerChanged(session)
  }

  func answerChanged(_ session: ResearchSession) {
    guard listeningSessionID == session.id else { return }
    if session.answer != answer, !answer.isEmpty {
      readings.cancel()
      isPreparing = false
      speaker?.stop()
      audioSession.deactivate()
      listening.reset()
      startedAtEar = false
      countedRead = false
      spokenFraction = 0
      blocks = []
      answer = ""
    }
    guard session.phase == .done else { return }
    guard offersListening(session) else { return close(session) }
    guard session.answer != answer else { return }
    answer = session.answer
    blocks = SpokenAnswer.blocks(session.answer)
    perform(listening.answerReady())
  }

  func toggleSpeaker(_ session: ResearchSession) {
    guard listeningSessionID == session.id else { return }
    perform(listening.toggleSpeaker())
  }

  func close(_ session: ResearchSession) {
    guard listeningSessionID == session.id else { return }
    close()
  }

  func close() {
    proximity.stop()
    listeningSessionID = nil
    listening = EarListening()
    blocks = []
    answer = ""
    spokenFraction = 0
    stop()
  }

  func sample(_ name: String) {
    guard isReady else { return }
    stop()
    voice = name
    sampling = name
    Task {
      do {
        let speaker = try await loadSpeaker()
        guard sampling == name else { return }
        try await speaker.setVoice(name)
        guard sampling == name else { return }
        guard route(.speaker) else { return sampling = nil }
        speaker.play([String(localized: "Hi, I’m \(name). I’ll read your Browse for Me answers aloud.")])
      } catch {
        sampling = nil
        BrowseForMeHost.shared.countTalkToMe("failed")
      }
    }
  }

  func stop() {
    readings.cancel()
    isPreparing = false
    sampling = nil
    speaker?.stop()
    speaker?.finishRecording()
    if listening.isPlaying { listening.routeFailed() }
    audioSession.deactivate()
  }

  private func proximityChanged(_ near: Bool) {
    perform(listening.proximity(isNear: near))
  }

  private func perform(_ command: EarListening.Command) {
    switch command {
    case .none:
      return
    case .start(let output):
      startedAtEar = output == .earpiece
      speak(from: 0)
    case .resume(let output):
      guard let speaker, speaker.isSpeaking else { return speak(from: 0) }
      guard route(output) else { return listening.routeFailed() }
      speaker.resume()
    case .reroute(let output):
      guard route(output) else { return listening.routeFailed() }
    case .pause:
      speaker?.pause()
      audioSession.deactivate()
    }
  }

  private func speak(from index: Int) {
    let id = listeningSessionID
    let texts = blocks
    isPreparing = speaker == nil
    readings.start(
      load: { try await self.loadSpeaker() },
      setVoice: { try await $0.setVoice(self.voice) },
      settled: { self.isPreparing = false },
      play: { speaker in
        guard self.listeningSessionID == id, self.listening.isPlaying, let current = self.listening.output else { return }
        guard self.route(current) else { return self.listening.routeFailed() }
        speaker.play(texts, from: index)
      },
      failed: {
        guard self.listeningSessionID == id else { return }
        BrowseForMeHost.shared.countTalkToMe("failed")
        self.listening.routeFailed()
        self.audioSession.deactivate()
      }
    )
  }

  private func prepareSpeaker() {
    guard speaker == nil, !speakerLoad.isLoading else { return }
    Task { _ = try? await loadSpeaker() }
  }

  private func loadSpeaker() async throws -> TalkSpeaker {
    try await speakerLoad.load(
      input: {
        guard let directory = modelsDirectory() else { throw CancellationError() }
        return (directory: directory, voice: voice)
      },
      make: { input in
        try await TalkSpeaker.load(models: input.directory, voice: input.voice)
      },
      configure: { self.configure($0) }
    )
  }

  private func configure(_ made: TalkSpeaker) {
    made.rate = Float(speed)
    made.onFinished = { [weak self] in self?.finishedSpeaking() }
    made.onProgress = { [weak self] fraction in self?.progressed(fraction) }
    made.onFirstAudio = { [weak self] waited in self?.firstAudio(after: waited) }
    made.onFailure = { [weak self] message in self?.failed(message) }
    guard PhoneTestBuild.isOn, let path = UserDefaults.standard.string(forKey: Self.recordKey), !path.isEmpty else { return }
    let url = URL(fileURLWithPath: path)
    try? made.record(to: url)
    let transcriptURL = url.appendingPathExtension("txt")
    FileManager.default.createFile(atPath: transcriptURL.path, contents: nil)
    transcript = try? FileHandle(forWritingTo: transcriptURL)
    transcriptStart = .now
    made.onUtterance = { [weak self] index, text in self?.note(index, text) }
  }

  private func note(_ index: Int, _ text: String) {
    let elapsed = (ContinuousClock.now - transcriptStart).components
    let seconds = Double(elapsed.seconds) + Double(elapsed.attoseconds) / 1e18
    let output = sampling != nil ? "sample" : listening.output == .earpiece ? "earpiece" : "speaker"
    let line = String(format: "%.2f\t%@\t%d\t%@\n", seconds, output, index, text.replacingOccurrences(of: "\n", with: " "))
    NSLog("TALKTOME utterance: %@", line)
    transcript?.write(Data(line.utf8))
  }

  private func finishedSpeaking() {
    if sampling != nil {
      sampling = nil
      audioSession.deactivate()
      return
    }
    guard listeningSessionID != nil else { return }
    listening.finished()
    spokenFraction = 1
    speaker?.finishRecording()
    audioSession.deactivate()
  }

  private func progressed(_ fraction: Double) {
    guard sampling == nil, listeningSessionID != nil else { return }
    spokenFraction = fraction
  }

  private func firstAudio(after waited: Duration) {
    NSLog("TALKTOME first audio after %@ (%@)", "\(waited)", sampling != nil ? "sample" : listening.output == .earpiece ? "earpiece" : "speaker")
    guard listeningSessionID != nil, sampling == nil, !countedRead else { return }
    countedRead = true
    BrowseForMeHost.shared.countTalkToMe("answers_read")
    if startedAtEar { BrowseForMeHost.shared.countTalkToMe("ear_listens") }
  }

  private func failed(_ message: String) {
    NSLog("TALKTOME failed: %@", message)
    BrowseForMeHost.shared.countTalkToMe("failed")
    stop()
  }

  private func route(_ output: ListeningOutput) -> Bool {
    let audio = AVAudioSession.sharedInstance()
    return audioSession.route {
      switch output {
      case .earpiece:
        try audio.setCategory(.playAndRecord, mode: .spokenAudio, options: [.allowBluetoothHFP])
        try audio.overrideOutputAudioPort(.none)
      case .speaker:
        try audio.setCategory(.playback, mode: .spokenAudio, options: [.duckOthers, .interruptSpokenAudioAndMixWithOthers])
      }
      try audio.setActive(true)
    } onFailure: { error in
      NSLog("TALKTOME audio route %@: %@", output == .earpiece ? "earpiece" : "speaker", error.localizedDescription)
      speaker?.pause()
      BrowseForMeHost.shared.countTalkToMe("route_failed")
    }
  }

  private func watchAudio() {
    let center = NotificationCenter.default
    if #available(iOS 27, *) {
      observers.append(center.addObserver(forName: AVAudioSession.didBecomeInactiveNotification, object: nil, queue: .main) { [weak self] note in
        let context = note.userInfo?[AVAudioSession.deactivationContextKey] as? AVAudioSession.DeactivationContext
        let bySystem = context?.source != .app
        MainActor.assumeIsolated { if bySystem { self?.interrupted() } }
      })
    } else {
      observers.append(center.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
        let began = (note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt).flatMap(AVAudioSession.InterruptionType.init) == .began
        MainActor.assumeIsolated { if began { self?.interrupted() } }
      })
    }
    observers.append(center.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) { [weak self] note in
      let lost = (note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt).flatMap(AVAudioSession.RouteChangeReason.init) == .oldDeviceUnavailable
      MainActor.assumeIsolated { if lost { self?.interrupted() } }
    })
    observers.append(center.addObserver(forName: AVAudioSession.mediaServicesWereResetNotification, object: nil, queue: .main) { [weak self] _ in
      MainActor.assumeIsolated { self?.servicesReset() }
    })
    observers.append(center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { [weak self] _ in
      MainActor.assumeIsolated { self?.wentToBackground() }
    })
    observers.append(center.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
      MainActor.assumeIsolated { self?.cameToForeground() }
    })
  }

  private func interrupted() {
    if sampling != nil { return stop() }
    guard listening.isPlaying else { return }
    speaker?.pause()
    listening.routeFailed()
    audioSession.deactivate()
  }

  private func wentToBackground() {
    interrupted()
    proximity.stop()
    perform(listening.proximity(isNear: false))
  }

  private func cameToForeground() {
    guard listeningSessionID != nil else { return }
    proximity.start()
  }

  private func servicesReset() {
    stop()
    speakerLoad.cancel()
  }

  private func overrideDirectory() -> URL? {
    guard !overrideRemoved else { return nil }
    return Self.testBuildModels()
  }

  static func testBuildModels() -> URL? {
    guard PhoneTestBuild.isOn, let path = UserDefaults.standard.string(forKey: modelsOverrideKey), !path.isEmpty else { return nil }
    let url = URL(fileURLWithPath: path, isDirectory: true)
    return FileManager.default.fileExists(atPath: url.appending(path: "bundle.json").path) ? url : nil
  }

  private func modelsDirectory() -> URL? {
    overrideDirectory() ?? VoiceDownload.installed()
  }

  static func folderSize(_ url: URL) -> Int? {
    guard let files = FileManager.default.enumerator(at: url, includingPropertiesForKeys: [.totalFileAllocatedSizeKey, .isRegularFileKey]) else { return nil }
    var total = 0
    for case let file as URL in files {
      let values = try? file.resourceValues(forKeys: [.totalFileAllocatedSizeKey, .isRegularFileKey])
      if values?.isRegularFile == true { total += values?.totalFileAllocatedSize ?? 0 }
    }
    return total
  }
}

