import { useState } from "react";
import type { Node, SortOrder } from "../types";

interface Props {
    node: Node;
    onUpdate: (
        id: string,
        update: {
            name?: string;
            sort_order?: SortOrder;
            remark?: string | null;
            tags?: string[];
            rating?: number | null;
        }
    ) => Promise<void>;
    onDelete: (id: string) => Promise<void>;
    onClose: () => void;
}

export default function MetadataPanel({ node, onUpdate, onDelete, onClose }: Props) {
    const [name, setName] = useState(node.name);
    const [remark, setRemark] = useState(node.remark ?? "");
    const [tagsStr, setTagsStr] = useState(node.tags.join(", "));
    const [rating, setRating] = useState(node.rating ?? 0);
    const [sortOrder, setSortOrder] = useState<SortOrder>(node.sort_order);

    const save = async () => {
        await onUpdate(node.id, {
            name: name !== node.name ? name : undefined,
            remark: remark || null,
            tags: tagsStr
                .split(",")
                .map((t) => t.trim())
                .filter(Boolean),
            rating: rating > 0 ? rating : null,
            sort_order: node.node_type === "Folder" ? sortOrder : undefined,
        });
    };

    return (
        <div className="meta-panel">
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <h3>属性</h3>
                <button className="btn" style={{ fontSize: 12, padding: "2px 8px" }} onClick={onClose}>
                    ✕
                </button>
            </div>

            <label>名称</label>
            <input value={name} onChange={(e) => setName(e.target.value)} />

            <label>评分</label>
            <div className="stars" style={{ marginBottom: 12 }}>
                {[1, 2, 3, 4, 5].map((n) => (
                    <span
                        key={n}
                        className={`star ${n <= rating ? "active" : ""}`}
                        onClick={() => setRating(n === rating ? 0 : n)}
                    >
                        ★
                    </span>
                ))}
            </div>

            <label>标签（逗号分隔）</label>
            <input
                value={tagsStr}
                onChange={(e) => setTagsStr(e.target.value)}
                placeholder="tag1, tag2"
            />

            <label>备注</label>
            <textarea value={remark} onChange={(e) => setRemark(e.target.value)} />

            {node.node_type === "Folder" && (
                <>
                    <label>排序方式</label>
                    <select
                        value={sortOrder}
                        onChange={(e) => setSortOrder(e.target.value as SortOrder)}
                    >
                        <option value="NameAsc">名称 A→Z</option>
                        <option value="NameDesc">名称 Z→A</option>
                        <option value="CreatedAtAsc">创建时间 ↑</option>
                        <option value="CreatedAtDesc">创建时间 ↓</option>
                        <option value="RatingDesc">评分 ↓</option>
                    </select>
                </>
            )}

            <div className="meta-actions">
                <button className="btn" onClick={save}>
                    保存
                </button>
                <button className="btn btn-danger" onClick={() => onDelete(node.id)}>
                    删除
                </button>
            </div>
        </div>
    );
}
