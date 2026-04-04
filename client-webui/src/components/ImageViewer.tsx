import { useState, useEffect, useCallback, useRef } from 'react';
import type { ClientNode, NodeId } from '../types';
import { api } from '../api';

interface ImageViewerProps {
    images: ClientNode[];
    startIndex: number;
    onClose: () => void;
    onRate: (id: NodeId, rating: number | null) => Promise<void>;
    onDelete: (id: NodeId) => Promise<void>;
}

function isVideoFile(name: string): boolean {
    return /\.(mp4|webm|mkv|avi|mov|m4v)$/i.test(name);
}

/// 图片使用 resampled 端点（按需从服务端代理），视频使用原始 blob
function mediaUrl(node: ClientNode): string {
    if (isVideoFile(node.name)) {
        return api.blobUrl(node.blob_id!);
    }
    // 有原始文件缓存时用原始文件（清晰度更高），否则用 resampled（支持服务端代理）
    if (node.content_tier === 'Full') {
        return api.blobUrl(node.blob_id!);
    }
    return api.resampledUrl(node.blob_id!);
}

/** 图片加载失败时的内联占位符 */
function ImageErrorPlaceholder({ name, reason }: { name: string; reason: 'error' | 'offline' }) {
    return (
        <div className="flex flex-col items-center justify-center gap-3 text-gray-500 p-8 max-w-sm">
            {reason === 'offline' ? (
                <svg className="w-16 h-16" fill="none" stroke="currentColor" strokeWidth={1.5} viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round"
                        d="M3 3l18 18M10.585 10.586A2 2 0 0112 8m0 0a2 2 0 012 2m-2-2v.01M8.111 8.111A5 5 0 0112 7a5 5 0 015 5m-9.9-.9A9 9 0 0112 4a9 9 0 019 9" />
                </svg>
            ) : (
                <svg className="w-16 h-16" fill="none" stroke="currentColor" strokeWidth={1.5} viewBox="0 0 24 24">
                    <path strokeLinecap="round" strokeLinejoin="round"
                        d="M2.25 15.75l5.159-5.159a2.25 2.25 0 013.182 0l5.159 5.159m-1.5-1.5l1.409-1.409a2.25 2.25 0 013.182 0l2.909 2.909m-18 3.75h16.5a1.5 1.5 0 001.5-1.5V6a1.5 1.5 0 00-1.5-1.5H3.75A1.5 1.5 0 002.25 6v12a1.5 1.5 0 001.5 1.5zm10.5-11.25h.008v.008h-.008V8.25zm.375 0a.375.375 0 11-.75 0 .375.375 0 01.75 0z" />
                </svg>
            )}
            <span className="text-sm text-center">
                {reason === 'offline' ? '内容未缓存（服务端不可达）' : '图片加载失败'}
            </span>
            <span className="text-xs text-gray-600 truncate max-w-full">{name}</span>
        </div>
    );
}

/** 滚动模式下的单张图片项，独立管理加载错误状态 */
function ScrollItem({
    img,
    i,
    onSelect,
}: {
    img: ClientNode;
    i: number;
    onSelect: (i: number) => void;
}) {
    const [error, setError] = useState(false);
    return (
        <div
            data-idx={String(i)}
            className="flex items-center justify-center bg-black min-h-[200px]"
            onClick={() => onSelect(i)}
        >
            {isVideoFile(img.name) ? (
                <video
                    src={mediaUrl(img)}
                    controls
                    className="max-w-full block"
                    preload="none"
                />
            ) : error ? (
                <ImageErrorPlaceholder name={img.name} reason="error" />
            ) : (
                <img
                    src={mediaUrl(img)}
                    alt={img.name}
                    className="max-w-full block"
                    loading="lazy"
                    onError={() => setError(true)}
                />
            )}
        </div>
    );
}

export function ImageViewer({ images, startIndex, onClose, onRate, onDelete }: ImageViewerProps) {
    const [index, setIndex] = useState(startIndex);
    const [mode, setMode] = useState<'page' | 'scroll'>('page');
    const scrollRef = useRef<HTMLDivElement>(null);
    // 翻页模式下当前图片的加载状态
    const [imgError, setImgError] = useState<'error' | 'offline' | null>(null);

    const current = images[index] ?? images[Math.max(0, images.length - 1)];
    const total = images.length;

    // 外部 startIndex 变化时同步（例如删除后推进到下一张）
    useEffect(() => {
        setIndex(Math.min(startIndex, Math.max(0, images.length - 1)));
        setImgError(null);
    }, [startIndex]);

    // images 缩减时确保 index 不越界
    useEffect(() => {
        if (index >= images.length && images.length > 0) {
            setIndex(images.length - 1);
        }
    }, [images.length]);

    const goPrev = useCallback(() => {
        setIndex((i) => Math.max(0, i - 1));
        setImgError(null);
    }, []);

    const goNext = useCallback(() => {
        setIndex((i) => Math.min(images.length - 1, i + 1));
        setImgError(null);
    }, [images.length]);

    useEffect(() => {
        const handler = (e: KeyboardEvent) => {
            switch (e.key) {
                case 'Escape':
                    onClose();
                    break;
                case 'ArrowLeft':
                    goPrev();
                    break;
                case 'ArrowRight':
                    goNext();
                    break;
                case 'Delete':
                    if (current) onDelete(current.id);
                    break;
                default:
                    if (e.key >= '1' && e.key <= '5' && current) {
                        const r = parseInt(e.key);
                        onRate(current.id, current.rating === r ? null : r);
                    }
            }
        };
        window.addEventListener('keydown', handler);
        return () => window.removeEventListener('keydown', handler);
    }, [onClose, goPrev, goNext, current, onRate, onDelete]);

    // 翻页模式之外：index 变化时，滚动到对应图片
    useEffect(() => {
        if (mode === 'page') return;
        if (!scrollRef.current) return;
        const el = scrollRef.current.children[index] as HTMLElement;
        if (!el) return;
        scrollingToRef.current = true;
        el.scrollIntoView({ behavior: 'smooth', block: 'start' });
        // 延迟恢复 observer 响应，避免 scrollIntoView 触发 observer → setIndex → scrollIntoView 循环
        setTimeout(() => { scrollingToRef.current = false; }, 500);
    }, [index, mode]);

    // 滚动模式：用 IntersectionObserver 跟踪当前可见图片，更新 index
    // 通过 ref 避免 setIndex 触发 scrollIntoView 导致的循环滚动
    const scrollingToRef = useRef(false);
    useEffect(() => {
        if (mode !== 'scroll' || !scrollRef.current) return;
        const observer = new IntersectionObserver(
            (entries) => {
                if (scrollingToRef.current) return;
                let best: { ratio: number; idx: number } = { ratio: 0, idx: index };
                entries.forEach((entry) => {
                    const idx = parseInt((entry.target as HTMLElement).dataset.idx ?? '-1', 10);
                    if (idx >= 0 && entry.intersectionRatio > best.ratio) {
                        best = { ratio: entry.intersectionRatio, idx };
                    }
                });
                if (best.ratio > 0) setIndex(best.idx);
            },
            { threshold: [0.1, 0.5] }
        );
        const container = scrollRef.current;
        Array.from(container.children).forEach((el) => observer.observe(el));
        return () => observer.disconnect();
    }, [mode, images.length]);

    if (!current) return null;

    return (
        <div className="fixed inset-0 z-50 bg-black flex flex-col">
            {/* 顶部栏 */}
            <div className="flex items-center justify-between px-4 py-2 bg-black/80 flex-shrink-0">
                <div className="flex items-center gap-3">
                    <button onClick={onClose} className="text-gray-400 hover:text-white text-lg">
                        ✕
                    </button>
                    <span className="text-gray-300 text-sm">
                        第 {index + 1}/{total} 页
                    </span>
                    <span className="text-gray-500 text-sm truncate max-w-64">{current.name}</span>
                </div>

                <div className="flex items-center gap-3">
                    {/* 评分：点击同一星取消，或点✕清除 */}
                    <div className="flex gap-0.5 items-center">
                        {[1, 2, 3, 4, 5].map((star) => (
                            <button
                                key={star}
                                onClick={() => onRate(current.id, current.rating === star ? null : star)}
                                className={`text-lg ${current.rating != null && star <= current.rating
                                    ? 'text-yellow-400'
                                    : 'text-gray-600 hover:text-yellow-300'
                                    }`}
                            >
                                ★
                            </button>
                        ))}
                        {current.rating != null && (
                            <button
                                onClick={() => onRate(current.id, null)}
                                className="text-gray-500 hover:text-gray-300 text-sm ml-1"
                                title="清除评分"
                            >
                                ✕
                            </button>
                        )}
                    </div>

                    {/* 模式切换 */}
                    <button
                        onClick={() => setMode(mode === 'page' ? 'scroll' : 'page')}
                        className="px-2 py-1 bg-gray-800 text-gray-300 rounded text-xs hover:bg-gray-700"
                    >
                        {mode === 'page' ? '切换滚动' : '切换翻页'}
                    </button>

                    {/* 删除 */}
                    <button
                        onClick={() => onDelete(current.id)}
                        className="px-2 py-1 bg-red-800 text-red-200 rounded text-xs hover:bg-red-700"
                    >
                        删除
                    </button>
                </div>
            </div>

            {/* 内容区域 */}
            {mode === 'page' ? (
                <div className="flex-1 flex items-center justify-center relative select-none overflow-hidden">
                    <button
                        onClick={goPrev}
                        disabled={index === 0}
                        className="absolute left-0 top-0 bottom-0 w-1/4 flex items-center justify-start pl-4
                       text-white/0 hover:text-white/60 transition disabled:hidden z-10"
                    >
                        <span className="text-4xl">‹</span>
                    </button>

                    {isVideoFile(current.name) ? (
                        <video
                            key={current.id}
                            src={mediaUrl(current)}
                            controls
                            autoPlay
                            className="max-h-full max-w-full object-contain"
                        />
                    ) : imgError ? (
                        <ImageErrorPlaceholder name={current.name} reason={imgError} />
                    ) : (
                        <img
                            key={current.id}
                            src={mediaUrl(current)}
                            alt={current.name}
                            className="max-h-full max-w-full object-contain"
                            onError={() => setImgError('error')}
                        />
                    )}

                    <button
                        onClick={goNext}
                        disabled={index === total - 1}
                        className="absolute right-0 top-0 bottom-0 w-1/4 flex items-center justify-end pr-4
                       text-white/0 hover:text-white/60 transition disabled:hidden z-10"
                    >
                        <span className="text-4xl">›</span>
                    </button>
                </div>
            ) : (
                // 滚动模式：图片无缝堆叠，IntersectionObserver 跟踪当前位置
                <div ref={scrollRef} className="flex-1 overflow-y-auto">
                    {images.map((img, i) => (
                        <ScrollItem key={img.id} img={img} i={i} onSelect={setIndex} />
                    ))}
                </div>
            )}
        </div>
    );
}
