import { useState, useEffect, useCallback, useRef } from "react";
import type { Node } from "../types";
import { api } from "../api";

interface Props {
    images: Node[];
    initialIndex: number;
    onClose: () => void;
    onRate: (id: string, rating: number | null) => Promise<void>;
    onDelete: (id: string) => Promise<void>;
}

export default function ImageViewer({ images, initialIndex, onClose, onRate, onDelete }: Props) {
    const [index, setIndex] = useState(initialIndex);
    const [mode, setMode] = useState<"page" | "scroll">("page");
    const scrollRef = useRef<HTMLDivElement>(null);

    const current = images[index];

    const goPrev = useCallback(() => {
        setIndex((i) => Math.max(0, i - 1));
    }, []);

    const goNext = useCallback(() => {
        setIndex((i) => Math.min(images.length - 1, i + 1));
    }, [images.length]);

    useEffect(() => {
        const handler = (e: KeyboardEvent) => {
            if (e.key === "Escape") onClose();
            if (e.key === "ArrowLeft") goPrev();
            if (e.key === "ArrowRight") goNext();
            // 数字键快速评分
            if (e.key >= "1" && e.key <= "5") {
                const rating = parseInt(e.key);
                if (current) onRate(current.id, rating);
            }
            if (e.key === "0" && current) {
                onRate(current.id, null);
            }
        };
        window.addEventListener("keydown", handler);
        return () => window.removeEventListener("keydown", handler);
    }, [onClose, goPrev, goNext, current, onRate]);

    // 滚动模式切换后，滚动到当前图片
    useEffect(() => {
        if (mode === "scroll" && scrollRef.current) {
            const imgs = scrollRef.current.querySelectorAll("img");
            imgs[index]?.scrollIntoView({ behavior: "instant", block: "center" });
        }
    }, [mode, index]);

    const handleDelete = async () => {
        if (!current || !confirm(`删除 ${current.name}？`)) return;
        await onDelete(current.id);
    };

    return (
        <div className="viewer-overlay">
            <div className="viewer-header">
                <span className="title">{current?.name}</span>
                <span className="page-info">
                    {index + 1} / {images.length}
                </span>
                <div style={{ display: "flex", gap: 8 }}>
                    <button
                        className="btn"
                        style={{ fontSize: 12, padding: "4px 10px" }}
                        onClick={() => setMode(mode === "page" ? "scroll" : "page")}
                    >
                        {mode === "page" ? "滚动模式" : "翻页模式"}
                    </button>
                    <button
                        className="btn"
                        style={{ fontSize: 12, padding: "4px 10px" }}
                        onClick={onClose}
                    >
                        ✕
                    </button>
                </div>
            </div>

            {mode === "page" ? (
                <div className="viewer-body">
                    <div className="viewer-nav prev" onClick={goPrev}>
                        ‹
                    </div>
                    {current?.blob_id && (
                        <img
                            key={current.id}
                            src={api.blobUrl(current.blob_id)}
                            alt={current.name}
                            draggable={false}
                        />
                    )}
                    <div className="viewer-nav next" onClick={goNext}>
                        ›
                    </div>
                </div>
            ) : (
                <div className="scroll-viewer" ref={scrollRef}>
                    {images.map((img, i) =>
                        img.blob_id ? (
                            <img
                                key={img.id}
                                src={api.blobUrl(img.blob_id)}
                                alt={img.name}
                                data-index={i}
                                onClick={() => setIndex(i)}
                                style={{
                                    outline: i === index ? "2px solid var(--accent)" : "none",
                                }}
                            />
                        ) : null
                    )}
                </div>
            )}

            <div className="viewer-footer">
                <Stars
                    value={current?.rating ?? 0}
                    onChange={(v) => current && onRate(current.id, v === current.rating ? null : v)}
                />
                <button className="btn btn-danger" onClick={handleDelete}>
                    删除
                </button>
            </div>
        </div>
    );
}

function Stars({ value, onChange }: { value: number; onChange: (v: number) => void }) {
    return (
        <div className="stars">
            {[1, 2, 3, 4, 5].map((n) => (
                <span
                    key={n}
                    className={`star ${n <= value ? "active" : ""}`}
                    onClick={() => onChange(n)}
                >
                    ★
                </span>
            ))}
        </div>
    );
}
