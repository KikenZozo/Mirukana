import test from 'node:test';
import assert from 'node:assert/strict';
import { pictureMissing, snapshot, missingPictureMessage } from '../video-health.js';

const ok = { readyState: 4, videoWidth: 1920, paused: false, currentTime: 12, decodedFrames: 300 };

test('a healthy video is left alone', () => assert.equal(pictureMissing(ok), null));
test('a container with no decodable video track is detected as soon as its metadata is read', () => {
  assert.equal(pictureMissing({ ...ok, videoWidth: 0, decodedFrames: 0 }), 'metadata');
});
test('before the metadata is known nothing is claimed', () => {
  assert.equal(pictureMissing({ ...ok, readyState: 0, videoWidth: 0 }), null);
});
test('no frame decoded after seconds of playback is detected', () => {
  assert.equal(pictureMissing({ ...ok, decodedFrames: 0 }), 'frames');
});
test('too early, or paused, or an unknown frame count, is not a verdict', () => {
  assert.equal(pictureMissing({ ...ok, decodedFrames: 0, currentTime: 0.4 }), null);
  assert.equal(pictureMissing({ ...ok, decodedFrames: 0, paused: true }), null);
  assert.equal(pictureMissing({ ...ok, decodedFrames: null }), null);
});
test('the snapshot reads the element and survives a webview without playback quality', () => {
  assert.deepEqual(snapshot({ readyState: 2, videoWidth: 0, paused: true, currentTime: 0 }), { readyState: 2, videoWidth: 0, paused: true, currentTime: 0, decodedFrames: null });
  assert.equal(snapshot({ readyState: 4, videoWidth: 8, paused: false, currentTime: 3, getVideoPlaybackQuality: () => ({ totalVideoFrames: 9 }) }).decodedFrames, 9);
  assert.match(missingPictureMessage(), /HEVC/);
});
