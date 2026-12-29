import { perform, type Work } from './diagramWork';

self.onmessage = ({ data }: MessageEvent<Work>) => self.postMessage(perform(data));
