import Foundation
import XCTest
@testable import TapeDeckKit

final class StreamFormatInfoTests: XCTestCase {
    func testFormattedLabelsMatchExpectedStyles() {
        XCTAssertEqual(StreamFormatInfo(codec: "aac", bitrateKbps: 128).label, "AAC 128 kbps")
        XCTAssertEqual(StreamFormatInfo(codec: "flac", sampleRateHz: 44_100).label, "FLAC 44.1kHz")
        XCTAssertEqual(StreamFormatInfo(codec: "mp3", bitrateKbps: 320, sampleRateHz: 44_100).label, "MP3 320/44.1kHz")
        XCTAssertEqual(StreamFormatInfo(codec: "alac", sampleRateHz: 48_000).label, "ALAC 48kHz")
        XCTAssertEqual(StreamFormatInfo(codec: "opus").label, "OPUS")
    }

    func testFromHeadersIsCaseInsensitive() {
        let info = StreamFormatInfo.fromHeaders([
            "x-tapedeck-codec": "mp4a",
            "X-Tapedeck-Bitrate-Kbps": "256",
            "X-Tapedeck-Sample-Rate": "48000",
        ])
        XCTAssertEqual(info, StreamFormatInfo(codec: "AAC", bitrateKbps: 256, sampleRateHz: 48_000))
        XCTAssertEqual(info?.label, "AAC 256/48kHz")
        XCTAssertNil(StreamFormatInfo.fromHeaders(["X-Tapedeck-Bitrate-Kbps": "128"]))
    }

    func testFourCCAndExtensionMapping() {
        XCTAssertEqual(StreamFormatInfo.codecName(forFourCC: 0x61616320), "AAC")
        XCTAssertEqual(StreamFormatInfo.codecName(forFourCC: 0x666C6163), "FLAC")
        XCTAssertEqual(StreamFormatInfo.codecName(forFourCC: 0x2E6D7033), "MP3")
        XCTAssertEqual(StreamFormatInfo.codecName(forExtension: "m4a"), "AAC")
        XCTAssertEqual(StreamFormatInfo.codecName(forExtension: "flac"), "FLAC")
    }
}
