// raycn-dictate：RayCN 的听写小工具（macOS Speech 框架，优先使用本地 / 离线识别）
//
// 用法：raycn-dictate [语言=zh-CN] [仅本地=1] [停顿秒数=2.5] [最长秒数=60]
// 标准输出每行一个 JSON：
//   {"type":"ready","onDevice":true}  {"type":"partial","text":"…"}  {"type":"ending"}
//   {"type":"final","text":"…"}       {"type":"error","message":"…"}
// 标准输入收到任意一行 = 结束录音并输出最终结果；输入 "cancel" 或 stdin 关闭 = 直接退出。
//
// 由 build.rs 在 cargo build 时用 swiftc 编译，Info.plist 嵌入在可执行文件里（麦克风 / 语音识别权限说明）。

import AVFoundation
import Foundation
import Speech

func emit(_ obj: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: obj),
          let line = String(data: data, encoding: .utf8),
          let out = (line + "\n").data(using: .utf8) else { return }
    FileHandle.standardOutput.write(out)
}

func fail(_ message: String, code: Int32) -> Never {
    emit(["type": "error", "message": message])
    exit(code)
}

let args = CommandLine.arguments
let localeId = args.count > 1 ? args[1] : "zh-CN"
let onDeviceOnly = args.count > 2 ? args[2] != "0" : true
let silenceSecs = args.count > 3 ? (Double(args[3]) ?? 2.5) : 2.5
let maxSecs = args.count > 4 ? (Double(args[4]) ?? 60) : 60

final class Dictator {
    let recognizer: SFSpeechRecognizer
    let engine = AVAudioEngine()
    let request = SFSpeechAudioBufferRecognitionRequest()
    var task: SFSpeechRecognitionTask?
    var lastText = ""
    var lastChange = Date()
    let startTime = Date()
    var ending = false
    var finished = false

    init(recognizer: SFSpeechRecognizer) {
        self.recognizer = recognizer
    }

    func start() {
        request.shouldReportPartialResults = true
        if recognizer.supportsOnDeviceRecognition {
            request.requiresOnDeviceRecognition = true
        } else if onDeviceOnly {
            fail("这台 Mac 暂不支持「\(localeId)」的本地语音识别：在 系统设置 → 键盘 → 听写 中打开听写并添加该语言，或在配置里把 dictation_on_device_only 设为 false", code: 4)
        }
        if #available(macOS 13.0, *) {
            request.addsPunctuation = true
        }

        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        if format.sampleRate == 0 || format.channelCount == 0 {
            fail("没有找到可用的麦克风", code: 5)
        }
        let req = request
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
            req.append(buffer)
        }
        engine.prepare()
        do {
            try engine.start()
        } catch {
            fail("无法启动麦克风：\(error.localizedDescription)", code: 5)
        }

        task = recognizer.recognitionTask(with: request) { [weak self] result, error in
            DispatchQueue.main.async {
                self?.handle(result: result, error: error)
            }
        }
        emit(["type": "ready", "onDevice": request.requiresOnDeviceRecognition])

        _ = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] _ in
            self?.tick()
        }
    }

    func handle(result: SFSpeechRecognitionResult?, error: Error?) {
        if finished { return }
        if let r = result {
            let text = r.bestTranscription.formattedString
            if text != lastText {
                lastText = text
                lastChange = Date()
            }
            if r.isFinal {
                finish()
                return
            }
            emit(["type": "partial", "text": text])
        }
        if let e = error {
            // 结束录音后的「没有检测到语音」之类的错误不算失败
            if ending || !lastText.isEmpty {
                finish()
            } else {
                fail("语音识别失败：\(e.localizedDescription)", code: 6)
            }
        }
    }

    func tick() {
        if finished { return }
        let now = Date()
        if ending {
            // 结束录音后最多再等 3 秒最终结果
            if now.timeIntervalSince(lastChange) > 3 { finish() }
            return
        }
        if now.timeIntervalSince(startTime) > maxSecs {
            end()
            return
        }
        if !lastText.isEmpty && silenceSecs > 0 && now.timeIntervalSince(lastChange) > silenceSecs {
            end()
        }
    }

    func end() {
        if ending || finished { return }
        ending = true
        lastChange = Date()
        engine.stop()
        engine.inputNode.removeTap(onBus: 0)
        request.endAudio()
        emit(["type": "ending"])
    }

    func finish() {
        if finished { return }
        finished = true
        if !ending {
            engine.stop()
            engine.inputNode.removeTap(onBus: 0)
        }
        emit(["type": "final", "text": lastText])
        exit(0)
    }
}

guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: localeId)) else {
    fail("不支持的听写语言：\(localeId)", code: 2)
}

var dictator: Dictator?

// RayCN 通过标准输入通知结束
DispatchQueue.global().async {
    while let line = readLine() {
        if line.trimmingCharacters(in: .whitespaces) == "cancel" { exit(0) }
        DispatchQueue.main.async { dictator?.end() }
    }
    // stdin 关闭 = RayCN 已退出
    exit(0)
}

SFSpeechRecognizer.requestAuthorization { status in
    DispatchQueue.main.async {
        switch status {
        case .authorized:
            AVCaptureDevice.requestAccess(for: .audio) { granted in
                DispatchQueue.main.async {
                    if !granted {
                        fail("没有麦克风权限：在 系统设置 → 隐私与安全性 → 麦克风 中允许", code: 3)
                    }
                    let d = Dictator(recognizer: recognizer)
                    dictator = d
                    d.start()
                }
            }
        case .denied, .restricted:
            fail("没有语音识别权限：在 系统设置 → 隐私与安全性 → 语音识别 中允许", code: 3)
        case .notDetermined:
            fail("语音识别权限还没有确定，请再试一次", code: 3)
        @unknown default:
            fail("无法获取语音识别权限", code: 3)
        }
    }
}

RunLoop.main.run()
