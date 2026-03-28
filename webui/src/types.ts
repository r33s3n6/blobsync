export interface Node {
    id: string;
    parent_id: string | null;
    name: string;
    node_type: "Folder" | "File";
    blob_id: string | null;
    sort_order: SortOrder;
    remark: string | null;
    tags: string[];
    rating: number | null;
    version: number;
    deleted: boolean;
    created_at: string;
    updated_at: string;
}

export type SortOrder =
    | "NameAsc"
    | "NameDesc"
    | "CreatedAtAsc"
    | "CreatedAtDesc"
    | "RatingDesc"
    | "SizeAsc"
    | "SizeDesc";

export interface ImportResult {
    root_node_id: string;
    folders_created: number;
    files_created: number;
    bytes_total: number;
}
